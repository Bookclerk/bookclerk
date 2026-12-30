//! Precomputed Discover shelves: the two queued jobs and the stored read.
//!
//! Discover used to rebuild every shelf inside the page request. Now:
//!
//! 1. [`fetch_subject_candidates`] (the `discover_candidates` job) picks one
//!    subject's seeds (their books, listening, ratings and wishlist, with the
//!    household's books blended in while they have fewer than
//!    [`OWN_TASTE_THRESHOLD`] of their own), asks **every** deployed
//!    storefront about them concurrently, and stores each store's answer as
//!    soon as it arrives. A thin taste also browses each store's
//!    [`STARTER_GENRES`], and every taste the genres it leans to
//!    ([`taste_genres`]). Every title a store returns is resolved into the
//!    shared catalog pool (`store_listings`, prices in `listing_offers`);
//!    the subject's `discover_candidates` rows refer to those listings.
//!    Storefront answers are cached for a day in `discover_store_calls` as
//!    the listings they returned, shared by every subject.
//! 2. [`rank_subject_feed`] (the `discover_feed` job) ranks the stored
//!    candidates against the same taste, with no network, and stores the
//!    shelves.
//! 3. [`stored_subject_feed`] reads them back for the page, dropping the
//!    subject's hidden shelves and joining each card's catalog metadata
//!    (description, cover, …) from the subject's listings in the pool, which
//!    the stored feed leaves out.
//!
//! See `docs/internals/discovery.md`, *Precomputed shelves*.

use bookclerk_config::task::JoinSetExt as _;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::Duration;

use crate::listening::ListeningSignal;
use bookclerk_library::{
    CandidateRef, CandidateStore, DiscoverSubject, GlobalQueueEntry, LibraryStore, OfferAudience,
    RequestStatus, SeedScope, StoreCallHit, StoreCallKind, TasteBase, TasteInputDigest,
    TasteInputFence, TastePublication, TastePublished, TasteRevision, TasteTitle,
};
use bookclerk_source::{
    CatalogHit, CatalogSearchField, CatalogSearchOpts, CatalogSearchSort, ContentSource,
    PriceLookup, PurchaseHintOpts, SourceError, SourceRegistry,
};
use chrono::{DateTime, Utc};
use sha2::{Digest, Sha256};
use tokio::task::JoinSet;

use crate::candidates::{
    apply_seed_title, candidate_is_owned, insert_candidate, select_taste_seeds, SeedTitle,
    StorefrontCandidate,
};
use crate::error::Result;
use crate::pool::{
    candidate_from_listing, candidate_from_stored, catalog_listing, PooledCandidate,
};
use crate::recommend::{
    engagement_by_book, feed_from_recommendations, owned_identity_sets, rank_candidates,
    RecommendOptions, TasteWeights,
};
use crate::shelves::{shelf_is_disabled, DiscoverFeed};
use crate::stored_feed::{
    decode_stored_feed, encode_stored_feed, feed_needs_pool, join_feed, CandidatePool, DecodedFeed,
    ScoringContext,
};
use crate::stored_taste::{is_fresh, taste_budget, StoredTaste};

/// Longest one storefront call may take before its store moves on.
pub const STORE_CALL_TIMEOUT: Duration = Duration::from_secs(10);

/// How long one store may keep starting new calls in a fetch.
///
/// A store that is slow on every call stops asking once this has passed
/// and saves what it has, so it delays the subject's ranking by at most
/// this plus one [`STORE_CALL_TIMEOUT`].
pub const STORE_FETCH_DEADLINE: Duration = Duration::from_secs(20);

/// How long a cached storefront answer is reused (the daily refresh).
pub const STORE_CALL_MAX_AGE: chrono::Duration = chrono::Duration::hours(24);

/// Most open wishlist titles used as seeds, after the subject's books.
const WISHLIST_SEED_LIMIT: usize = 4;

/// Books and listens of their own a subject needs before the household's
/// books stop blending into their taste.
pub const OWN_TASTE_THRESHOLD: usize = 5;

/// The most a household book counts in a member's taste while it blends
/// in, relative to one of their own ([`household_blend_weight`]).
pub const HOUSEHOLD_BLEND_WEIGHT: f64 = 0.5;

/// The most all of the household's books together weigh as seeds of a
/// member's taste while they blend in: as much as eight books only held,
/// however large the library and whatever the household did with its
/// books. A big library then counts each book for less instead of
/// outweighing the few books and wishes that are the member's own.
pub const HOUSEHOLD_PRIOR_MASS: f64 = 4.0;

/// A member's rating below which a book is one they did not like: it is
/// no evidence of what they do like, whatever else is known of it.
pub const DISLIKED_BELOW: f32 = 3.0;

/// Whether `book` carries a rating that says it was not liked.
fn is_disliked(book: &TasteTitle) -> bool {
    book.rating_overall
        .is_some_and(|rating| rating > 0.0 && rating < DISLIKED_BELOW)
}

/// Takes the books rated below [`DISLIKED_BELOW`] out of `books`, and
/// their rows out of `listening`.
///
/// A low rating is the clearest thing a person says about a book, so
/// holding it, finishing it and the hours spent on it stop counting as
/// liking it: it seeds no axis, no store query, no liked author, narrator
/// or series. It is not counted against anything either: one disliked
/// book says nothing of its genre.
fn drop_disliked(books: &mut Vec<TasteTitle>, listening: &mut Vec<ListeningSignal>) {
    let disliked = disliked_works(books);
    if disliked.is_empty() {
        return;
    }
    books.retain(|book| !disliked.contains(&book.work_id));
    listening.retain(|row| {
        row.work_id
            .as_ref()
            .is_none_or(|work| !disliked.contains(work))
    });
}

/// The works of the `books` rated below [`DISLIKED_BELOW`].
fn disliked_works(books: &[TasteTitle]) -> HashSet<String> {
    books
        .iter()
        .filter(|book| is_disliked(book))
        .map(|book| book.work_id.clone())
        .collect()
}

/// Whether a wish may shape a taste and be asked of the stores for it:
/// the one decision every use of a wish goes through (its work as a seed
/// of the profile, its title as a store seed and as the name of a wish
/// shelf).
///
/// A wish for a work the person left out of their taste, may not see, or
/// rated low themselves, does not: what they said of the book outright
/// counts over having wished for it once. Another person's low rating
/// does not undo their wish. The wish itself is not touched; it stays on
/// their wishlist and in the request queue. A wish whose work is not
/// known yet has nothing said of it and counts.
///
/// # Arguments
///
/// * `wish` - The wish.
/// * `excluded` - The works the person left out of their taste.
/// * `barred` - The works hidden from the person, and those rated low by
///   whoever the taste is of.
fn wish_shapes_taste(
    wish: &bookclerk_library::TitleRequestRecord,
    excluded: &std::collections::BTreeSet<String>,
    barred: &HashSet<String>,
) -> bool {
    wish.work_id.is_empty()
        || (!excluded.contains(&wish.work_id) && !barred.contains(&wish.work_id))
}

/// What each household book's weight is multiplied by in the taste of a
/// member with `own` pieces of evidence of their own.
///
/// [`household_blend_weight`], or less when the household's books
/// together would weigh more than that share of [`HOUSEHOLD_PRIOR_MASS`].
/// The bound is on what the books weigh as seeds, not on how many there
/// are: a household book someone finished and rated weighs eleven times
/// one that is only held, so a count alone let a library of finished
/// books outweigh a member's few wishes several times over.
///
/// # Arguments
///
/// * `own` - The member's books, listens and wishes.
/// * `mass` - What the household's books weigh together as seeds, before
///   any multiplier ([`crate::recommend::seed_weights`]).
#[must_use]
pub fn household_book_weight(own: usize, mass: f64) -> f64 {
    let each = household_blend_weight(own);
    let share = each / HOUSEHOLD_BLEND_WEIGHT;
    if mass > 0.0 {
        each.min(HOUSEHOLD_PRIOR_MASS * share / mass)
    } else {
        each
    }
}

/// How much a household book counts in the taste of a member with `own`
/// books, listens and wishes of their own, relative to one of those.
///
/// [`HOUSEHOLD_BLEND_WEIGHT`] with none or one of their own, then evenly
/// less with each further one, and nothing from [`OWN_TASTE_THRESHOLD`]:
/// the library stands in less the more is known of the person.
#[must_use]
pub fn household_blend_weight(own: usize) -> f64 {
    let left = OWN_TASTE_THRESHOLD.saturating_sub(own.max(1));
    let steps = OWN_TASTE_THRESHOLD.saturating_sub(1).max(1);
    // Both are at most the threshold, a handful.
    let share =
        f64::from(u32::try_from(left).unwrap_or(0)) / f64::from(u32::try_from(steps).unwrap_or(1));
    HOUSEHOLD_BLEND_WEIGHT * share
}

/// Seeds below which a fetch also browses each store's [`STARTER_GENRES`],
/// so a new library still gets shelves.
pub const STARTER_GENRE_MIN_SEEDS: usize = 5;

/// Genres browsed for a thin taste, in the order the stores are asked (the
/// call budget may stop before the end).
pub const STARTER_GENRES: [&str; 6] = [
    "Science Fiction",
    "Fantasy",
    "Mystery & Thriller",
    "Romance",
    "History & Biography",
    "Self-help",
];

/// Hits asked of a store for one browsed genre.
const STARTER_GENRE_HITS: usize = 24;

/// Most genres of a person's own taste each store is browsed for
/// ([`taste_genres`]).
pub const TASTE_GENRES: usize = 3;

/// Seeds a store is asked about before each taste genre, so the genres get
/// a share of a small call budget without taking it from the first seeds.
const SEEDS_PER_TASTE_GENRE: usize = 2;

/// Genre labels too broad to browse a store by: every store files most of
/// its catalog under them.
pub(crate) const BROAD_GENRES: [&str; 8] = [
    "fiction",
    "nonfiction",
    "non-fiction",
    "literature & fiction",
    "audiobooks",
    "audiobook",
    "books",
    "general",
];

/// The share of a taste's genre-tagged seeds a genre must be carried by to
/// be browsed (and at least [`TASTE_GENRE_MIN_SEEDS`] of them), so a label
/// a store files a handful of books under does not steer the shelves.
const TASTE_GENRE_MIN_SHARE: f64 = 0.1;

/// Fewest seeds a browsed taste genre must be carried by.
const TASTE_GENRE_MIN_SEEDS: usize = 2;

/// A more specific genre is browsed instead of its parent while it carries
/// at least this share of the parent's weight: a store's popular titles in
/// a broad genre ("Fantasy") are what everyone reads, not this person.
const TASTE_GENRE_NARROW_SHARE: f64 = 0.5;

/// The weight of the seed at `rank` (0 for the strongest): seeds come
/// strongest first, so a genre the closest books share counts most.
fn seed_fit(rank: usize) -> f64 {
    let rank = u32::try_from(rank).unwrap_or(u32::MAX);
    1.0 / (1.0 + f64::from(rank) / 8.0)
}

/// The genres a person's taste leans to, strongest first, as names of the
/// library's genre vocabulary: what each store is browsed for.
///
/// Each seed's genre text is resolved to vocabulary concepts (genre facet
/// only) the way a work's genres are, and each concept and its ancestors
/// count once per seed, weighted by the seed's place ([`seed_fit`]). A
/// genre is kept when at least [`TASTE_GENRE_MIN_SHARE`] of the seeds that
/// have genres (and [`TASTE_GENRE_MIN_SEEDS`]) carry it. A genre whose
/// kept child carries at least [`TASTE_GENRE_NARROW_SHARE`] of its weight,
/// and a root genre with any kept child, is left to the child, and a genre
/// related to one already chosen is skipped. Equal
/// weights keep the order the seeds name them in.
///
/// # Arguments
///
/// * `seeds` - The seeds of one fetch, strongest first.
#[must_use]
pub fn taste_genres(seeds: &[SeedTitle]) -> Vec<String> {
    let vocabulary = bookclerk_genres::Vocabulary::bundled();
    // (concept, weight, seeds naming it), in order of first mention
    let mut counted: Vec<(&bookclerk_genres::Concept, f64, usize)> = Vec::new();
    let mut tagged = 0usize;
    for (rank, seed) in seeds.iter().enumerate() {
        let Some(categories) = seed.categories.as_deref().filter(|c| !c.trim().is_empty()) else {
            continue;
        };
        let mut named: Vec<&bookclerk_genres::Concept> = Vec::new();
        for genre in bookclerk_library::genre_concepts_of(&[categories]) {
            let Ok(id) = bookclerk_genres::ConceptId::parse(&genre.id) else {
                continue;
            };
            let Some(concept) = vocabulary.concept(&id) else {
                continue;
            };
            if concept.facet != bookclerk_genres::Facet::Genre {
                continue;
            }
            for c in std::iter::once(concept).chain(vocabulary.ancestors(&id)) {
                if !named.iter().any(|n| n.id == c.id) {
                    named.push(c);
                }
            }
        }
        if named.is_empty() {
            continue;
        }
        tagged += 1;
        let fit = seed_fit(rank);
        for concept in named {
            match counted.iter_mut().find(|(c, _, _)| c.id == concept.id) {
                Some((_, weight, count)) => {
                    *weight += fit;
                    *count += 1;
                }
                None => counted.push((concept, fit, 1)),
            }
        }
    }
    // A share of a count, rounded up; counts are small, so the float is exact.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let share_min = (f64::from(u32::try_from(tagged).unwrap_or(u32::MAX)) * TASTE_GENRE_MIN_SHARE)
        .ceil() as usize;
    let min_seeds = TASTE_GENRE_MIN_SEEDS.max(share_min);
    let kept: Vec<&(&bookclerk_genres::Concept, f64, usize)> = counted
        .iter()
        .filter(|(_, _, count)| *count >= min_seeds)
        .collect();
    let weight_of = |id: &bookclerk_genres::ConceptId| {
        kept.iter()
            .find(|(c, _, _)| c.id == *id)
            .map_or(0.0, |(_, w, _)| *w)
    };
    let related = |a: &bookclerk_genres::Concept, b: &bookclerk_genres::Concept| {
        a.id == b.id
            || vocabulary.ancestors(&a.id).iter().any(|p| p.id == b.id)
            || vocabulary.ancestors(&b.id).iter().any(|p| p.id == a.id)
    };
    let mut ordered = kept.clone();
    // A stable sort: equal weights keep the order of first mention.
    ordered.sort_by(|a, b| b.1.total_cmp(&a.1));
    let mut chosen: Vec<&bookclerk_genres::Concept> = Vec::new();
    for (concept, weight, _) in ordered {
        if chosen.len() == TASTE_GENRES {
            break;
        }
        // A narrower kept child that carries most of the weight speaks for
        // this person, and a root is every store's broad shelf, so it is
        // browsed only when none of its children is kept.
        let children: Vec<f64> = kept
            .iter()
            .filter(|(child, _, _)| child.parent.as_ref() == Some(&concept.id))
            .map(|(child, _, _)| weight_of(&child.id))
            .collect();
        let narrower = children
            .iter()
            .any(|w| *w >= weight * TASTE_GENRE_NARROW_SHARE);
        if narrower || (concept.parent.is_none() && !children.is_empty()) {
            continue;
        }
        if chosen.iter().any(|c| related(c, concept)) {
            continue;
        }
        chosen.push(concept);
    }
    chosen.into_iter().map(|c| c.label.clone()).collect()
}

/// One call a store is asked in a fetch, after its deals.
#[derive(Debug, Clone, Copy)]
enum Ask<'a> {
    /// Titles near a seed.
    Seed(&'a SeedTitle),
    /// The popular titles of a genre.
    Genre(&'a str),
}

/// The calls of one store's fetch in the order they are made: the seeds,
/// with a taste genre after every [`SEEDS_PER_TASTE_GENRE`] of them, then
/// the taste genres still left, then the starter genres the taste did not
/// already name.
fn planned_asks<'a>(
    seeds: &'a [SeedTitle],
    taste_genres: &'a [String],
    starter_genres: &'a [String],
) -> Vec<Ask<'a>> {
    let mut asks = Vec::with_capacity(seeds.len() + taste_genres.len() + starter_genres.len());
    let mut genres = taste_genres.iter();
    for (n, seed) in seeds.iter().enumerate() {
        asks.push(Ask::Seed(seed));
        if (n + 1) % SEEDS_PER_TASTE_GENRE == 0 {
            asks.extend(genres.next().map(|genre| Ask::Genre(genre)));
        }
    }
    asks.extend(genres.map(|genre| Ask::Genre(genre)));
    asks.extend(
        starter_genres
            .iter()
            .filter(|starter| {
                !taste_genres
                    .iter()
                    .any(|genre| genre.eq_ignore_ascii_case(starter))
            })
            .map(|genre| Ask::Genre(genre)),
    );
    asks
}

/// Most distinct titles one store is asked to price at the end of a fetch,
/// in one `purchase_hints` call. Audible and Chirp take this in a few
/// upstream requests; a store that loops stops at its own budget and the
/// rest stay unpriced until a card asks live.
pub const PRICE_PRECOMPUTE_LIMIT: usize = 120;

/// Most bytes a stored feed's JSON may take once escaped as a JSON string.
///
/// A feed wider than one cell, statement or result of the database plugin
/// is stored as `discover_feed_parts` pieces, so this is not a cell limit:
/// it bounds what one ranking writes and one page read decodes. Each title
/// is stored once however many shelves hold it, without the metadata the
/// listing pool holds, so a feed of 200-deep shelves normally takes a
/// fraction of this; the budget is a backstop that cuts the shelves'
/// depth first.
pub const STORED_FEED_MAX_BYTES: usize = 512 * 1024;

/// One subject's taste: whose seeds Discover uses and what they read.
#[derive(Debug, Clone)]
pub struct SubjectTaste {
    /// Whether the taste is the subject's own or the household's.
    pub scope: SeedScope,
    /// Books whose finishes, ratings, series and authors shape the taste:
    /// the subject's own, then the household's blended in while the
    /// subject's own are fewer than [`OWN_TASTE_THRESHOLD`].
    pub books: Vec<TasteTitle>,
    /// How much each book in `books` counts; a blended household book is
    /// listed at [`HOUSEHOLD_BLEND_WEIGHT`], the subject's own count in full.
    pub weights: TasteWeights,
    /// The subject's listening rows (all rows for the household). While
    /// household books blend in, the household's rows for those books are
    /// added too, and count at their book's weight.
    pub listening: Vec<ListeningSignal>,
    /// The subject's open wishlist titles, newest first, used as extra seeds.
    pub wishlist: Vec<SeedTitle>,
    /// Display titles of `wishlist`, newest first.
    pub wish_titles: Vec<String>,
    /// The work of each of `wish_titles`, in the same order; empty for a
    /// wish that names no work.
    pub wish_title_works: Vec<String>,
    /// The works of every open wish that shapes the taste, each once: the
    /// subject's own, or everyone's for the household's taste. They are
    /// seed works beside `books` and count at
    /// [`crate::taste_axes::WISH_SEED_WEIGHT`] when the taste's axes are
    /// found.
    pub wish_work_ids: Vec<String>,
    /// When each work of `wish_work_ids` was last wished for: the newest
    /// open wish naming it. How new a seed's signal is weighs it
    /// (`profile_seeds`).
    pub wished_at: HashMap<String, DateTime<Utc>>,
    /// The works the subject visited from a message or a shelf and did
    /// nothing else with, each once, when they let visits count
    /// (`LibraryStore::engagement_taste_visits`). They count at most
    /// `VISIT_SEED_WEIGHT` each and `VISIT_SEED_MASS` together, and make no
    /// taste by themselves: a subject with only visits still has the household's.
    pub visited_work_ids: Vec<String>,
    /// Lowercase storefront ids the subject has an account with.
    pub linked_sources: HashSet<String>,
    /// Identifiers of every title the library holds, read with the taste so
    /// a subject job reads the library once.
    pub owned: OwnedIdentities,
    /// The languages the subject chose for their shelves in Preferences;
    /// `None` when they chose none, so their books say
    /// ([`crate::recommend::reader_languages`]).
    pub(crate) chosen_languages: Option<crate::recommend::ShelfLanguages>,
}

/// Identifiers of every title the library holds, used to keep titles the
/// library already has out of a subject's candidates and feed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OwnedIdentities {
    /// Upper-cased ASINs.
    pub asins: HashSet<String>,
    /// Canonical ISBN-13s.
    pub isbns: HashSet<String>,
    /// `source:product_id` keys and bare product ids.
    pub products: HashSet<String>,
}

impl OwnedIdentities {
    /// The identifiers of `books`.
    fn of(books: &[TasteTitle]) -> Self {
        let (asins, isbns, products) = owned_identity_sets(books);
        Self {
            asins,
            isbns,
            products,
        }
    }
}

impl SubjectTaste {
    /// The taste of a subject with nothing of their own who said the
    /// library's books are not to stand in: empty, and their own.
    fn nothing_of_their_own(owned: OwnedIdentities) -> Self {
        Self {
            scope: SeedScope::Own,
            books: Vec::new(),
            weights: TasteWeights::new(),
            listening: Vec::new(),
            wishlist: Vec::new(),
            wish_titles: Vec::new(),
            wish_title_works: Vec::new(),
            wish_work_ids: Vec::new(),
            wished_at: HashMap::new(),
            visited_work_ids: Vec::new(),
            linked_sources: HashSet::new(),
            owned,
            chosen_languages: None,
        }
    }

    /// The whole household's taste, for a subject with no signal of their own.
    fn household(
        books: Vec<TasteTitle>,
        listening: Vec<ListeningSignal>,
        wish_work_ids: Vec<String>,
        wished_at: HashMap<String, DateTime<Utc>>,
        linked_sources: HashSet<String>,
        owned: OwnedIdentities,
    ) -> Self {
        Self {
            scope: SeedScope::Household,
            books,
            weights: TasteWeights::new(),
            listening,
            wishlist: Vec::new(),
            wish_titles: Vec::new(),
            wish_title_works: Vec::new(),
            wish_work_ids,
            wished_at,
            visited_work_ids: Vec::new(),
            linked_sources,
            owned,
            chosen_languages: None,
        }
    }

    /// Everything the storefronts are asked about for this taste: its
    /// books ([`Self::book_seeds`]) and its wishes, taking turns.
    ///
    /// Only what may shape the taste is here: `books` and `wishlist` hold
    /// no work the person left out, may not see or rated low
    /// ([`load_subject_taste`]).
    fn store_seeds(
        &self,
        opts: &RecommendOptions,
        profile: Option<&crate::taste_profile::SemanticProfile>,
    ) -> Vec<SeedTitle> {
        let book_seeds = self.book_seeds(opts.storefront_seed_limit, &opts.region, profile);
        let wish_seeds: Vec<SeedTitle> = self
            .wishlist
            .iter()
            .cloned()
            .map(|mut s| {
                s.seed.region.clone_from(&opts.region);
                s
            })
            .collect();
        interleave_seeds(book_seeds, wish_seeds)
    }

    /// The seeds the storefronts are asked about: the subject's books by
    /// engagement, then the household's blended-in books, each capped.
    ///
    /// With a `profile` that has axes, the books of each interest take
    /// turns ([`by_interest`]), so a small call budget asks the stores
    /// about every interest and not only about the one with the most
    /// engaging books.
    fn book_seeds(
        &self,
        limit: usize,
        region: &str,
        profile: Option<&crate::taste_profile::SemanticProfile>,
    ) -> Vec<SeedTitle> {
        let engagement = engagement_by_book(&self.listening);
        let ranked = select_taste_seeds(&self.books, &engagement);
        // Own books first: a blended household book never displaces one.
        let (own, blended): (Vec<TasteTitle>, Vec<TasteTitle>) = ranked
            .into_iter()
            .partition(|b| !self.weights.contains_key(&b.work_id));
        let (own, blended) = match profile {
            Some(profile) => {
                /// The work a book is of.
                fn work(book: &TasteTitle) -> &str {
                    &book.work_id
                }
                (
                    by_interest(own, work, profile),
                    by_interest(blended, work, profile),
                )
            }
            None => (own, blended),
        };
        own.iter()
            .chain(blended.iter())
            .take(limit)
            .map(|b| SeedTitle::from_book(b, region))
            .collect()
    }
}

/// `books` (best first) with the interests of `profile` taking turns: the
/// best book of the first axis, of the second, and so on, then the second
/// best of each. Books on no axis take a turn of their own after the
/// axes. A profile with fewer than two axes changes nothing.
///
/// # Arguments
///
/// * `books` - The books, best first.
/// * `work` - The work id of a book.
/// * `profile` - The taste profile whose axes take turns.
fn by_interest<T>(
    books: Vec<T>,
    work: impl Fn(&T) -> &str,
    profile: &crate::taste_profile::SemanticProfile,
) -> Vec<T> {
    if profile.axes.len() < 2 {
        return books;
    }
    let axis_of = |work: &str| {
        profile
            .axes
            .iter()
            .position(|axis| axis.members.iter().any(|member| member.work_id == work))
            .unwrap_or(profile.axes.len())
    };
    let mut turns: Vec<std::collections::VecDeque<T>> = (0..=profile.axes.len())
        .map(|_| std::collections::VecDeque::new())
        .collect();
    let count = books.len();
    for book in books {
        let turn = axis_of(work(&book));
        turns[turn].push_back(book);
    }
    let mut out = Vec::with_capacity(count);
    while out.len() < count {
        for turn in &mut turns {
            out.extend(turn.pop_front());
        }
    }
    out
}

/// Loads one subject's taste.
///
/// A user or portal identity uses the books held by store accounts linked to
/// them, the household books they have listened to, and the works they
/// finished, rated or tagged (a local user with no portal identity has only
/// these), the listening rows
/// recorded for them (by identity id, or by provider and external user id on
/// rows recorded before the identity was known), and their open wishlist.
/// While they have fewer than [`OWN_TASTE_THRESHOLD`] books and listens of
/// their own, the rest of the household's books blend in at
/// [`household_blend_weight`], so a first wish or book adds to the shelves
/// they already had instead of replacing them. A work they left out of
/// their taste is no part of it, and with the library's books turned off
/// (`LibraryStore::taste_choices`) nothing of the household's stands in. With no signal of their own
/// at all (a new member, or a visitor who has connected no store yet), and
/// always for the operator, the household library is used as it stands.
/// The language they chose in Preferences, if any, comes with it.
///
/// # Arguments
///
/// * `library` - Library store.
/// * `subject` - Whose taste to load.
/// * `opts` - `include_listening` and `listening_providers` apply as on the page.
///
/// # Errors
///
/// Returns the library read error.
pub async fn load_subject_taste(
    library: &LibraryStore,
    subject: &DiscoverSubject,
    opts: &RecommendOptions,
) -> Result<SubjectTaste> {
    let preferences = library.get_user_preferences(&subject.key()).await?;
    let mut taste = gather_subject_taste(library, subject, opts).await?;
    taste.chosen_languages = crate::recommend::ShelfLanguages::of_preference(
        preferences.and_then(|p| p.discover_language).as_deref(),
    );
    Ok(taste)
}

/// The languages `subject` reads in: the one they chose in Preferences,
/// else the ones their shelves were last built for, else what their books
/// say.
///
/// The same rule as the shelves' (`reader_languages`).
/// The stored taste answers whatever its age, so a page does not read the
/// whole library; only a subject with no stored taste has theirs loaded.
///
/// # Arguments
///
/// * `library` - Library store.
/// * `subject` - Whose languages to tell.
/// * `opts` - As for [`load_subject_taste`].
///
/// # Errors
///
/// Returns the library read error.
pub async fn subject_languages(
    library: &LibraryStore,
    subject: &DiscoverSubject,
    opts: &RecommendOptions,
) -> Result<crate::recommend::ShelfLanguages> {
    let preferences = library.get_user_preferences(&subject.key()).await?;
    let chosen = crate::recommend::ShelfLanguages::of_preference(
        preferences.and_then(|p| p.discover_language).as_deref(),
    );
    if let Some(chosen) = chosen {
        return Ok(chosen);
    }
    let stored = library
        .get_discover_taste(subject)
        .await?
        .and_then(|row| StoredTaste::decode(&row.taste_json));
    if let Some(stored) = stored {
        return Ok(stored.languages);
    }
    let taste = gather_subject_taste(library, subject, opts).await?;
    Ok(crate::recommend::reader_languages(
        &taste.books,
        &taste.weights,
        &taste.listening,
    ))
}

/// The books, listening and wishes of [`load_subject_taste`], without the
/// subject's preferences.
///
/// # Errors
///
/// Returns the library read error.
async fn gather_subject_taste(
    library: &LibraryStore,
    subject: &DiscoverSubject,
    opts: &RecommendOptions,
) -> Result<SubjectTaste> {
    let mut household = library.taste_titles().await?;
    let owned = OwnedIdentities::of(&household);
    // What the person said of their taste: a work they left out is no
    // seed, though it is still held.
    let choices = library.taste_choices(subject).await?;
    household.retain(|book| !choices.excluded.contains(&book.work_id));
    // What the subject may not see is no part of their taste: a hidden
    // work would otherwise shape where an axis points, what it is called
    // and how a book scores, whatever a page then leaves out. A read
    // that fails builds nothing.
    let scope = bookclerk_control_plane::work_scope_for_subject(library, subject).await?;
    let open_wishes = library
        .list_title_requests(Some(RequestStatus::Open))
        .await?;
    let hidden = match &scope {
        Some(scope) => {
            // A wished work is asked about too: a wish for a book the
            // person may not see shapes nothing either.
            let wished: std::collections::BTreeSet<String> = open_wishes
                .iter()
                .filter(|wish| !wish.work_id.is_empty())
                .map(|wish| wish.work_id.clone())
                .collect();
            let ids = household
                .iter()
                .map(|book| book.work_id.clone())
                .chain(wished.iter().cloned())
                .collect::<std::collections::BTreeSet<String>>()
                .into_iter()
                .collect();
            let mut hidden = library.works_hidden_by(scope, ids).await?;
            // A work nobody holds has no row for the scope to judge, so
            // it comes back hidden. A wish for one is the person's own
            // words and stays theirs, unless it names by ASIN or ISBN a
            // book the library holds as another work and the scope
            // hides: that wish shapes nothing, as one for the held work
            // itself shapes nothing.
            let unjudged: Vec<String> = wished
                .into_iter()
                .filter(|id| hidden.contains(id))
                .collect();
            if !unjudged.is_empty() {
                let held = library.held_works(&unjudged).await?;
                let hidden_books: Vec<TasteTitle> = household
                    .iter()
                    .filter(|book| hidden.contains(&book.work_id))
                    .cloned()
                    .collect();
                let (asins, isbns, _) = crate::recommend::owned_identity_sets(&hidden_books);
                let names_hidden_book = |wish: &bookclerk_library::TitleRequestRecord| {
                    wish.asin
                        .as_deref()
                        .is_some_and(|asin| asins.contains(&asin.to_ascii_uppercase()))
                        || wish.isbn.as_deref().is_some_and(|isbn| {
                            isbns.contains(&bookclerk_enrich::canonicalize_isbn(isbn))
                        })
                };
                let kept: HashSet<&str> = open_wishes
                    .iter()
                    .filter(|wish| names_hidden_book(wish))
                    .map(|wish| wish.work_id.as_str())
                    .collect();
                for id in &unjudged {
                    if !held.contains(id) && !kept.contains(id.as_str()) {
                        hidden.remove(id);
                    }
                }
            }
            hidden
        }
        None => HashSet::new(),
    };
    household.retain(|book| !hidden.contains(&book.work_id));
    // The works still in the taste; a scoped subject's listening counts
    // only for these.
    let seen: Option<HashSet<String>> = scope
        .as_ref()
        .map(|_| household.iter().map(|book| book.work_id.clone()).collect());
    // The household's wishes are everyone's only for the operator, whose
    // taste the household's is. Anyone else's taste takes their own
    // wishes alone: another patron's wish is theirs.
    let operator = matches!(subject, DiscoverSubject::Operator);
    let work_ids: Vec<String> = household.iter().map(|t| t.work_id.clone()).collect();
    let states = library.user_title_states_for_works(&work_ids).await?;
    // The works of `wishes` that may shape the taste, each once, in
    // their order.
    let wished_works =
        |wishes: &mut dyn Iterator<Item = &bookclerk_library::TitleRequestRecord>,
         barred: &HashSet<String>| {
            let mut seen: HashSet<&str> = HashSet::new();
            wishes
                .filter(|wish| {
                    !wish.work_id.is_empty()
                        && wish_shapes_taste(wish, &choices.excluded, barred)
                        && seen.insert(wish.work_id.as_str())
                })
                .map(|wish| wish.work_id.clone())
                .collect::<Vec<String>>()
        };
    let all_listening = if opts.include_listening {
        let mut rows = library.list_listening_progress(None).await?;
        if !opts.listening_providers.is_empty() {
            rows.retain(|r| {
                opts.listening_providers
                    .iter()
                    .any(|p| p.eq_ignore_ascii_case(&r.provider))
            });
        }
        let mut signals = ListeningSignal::load(library, rows).await?;
        signals.retain(|r| {
            // A row tied to no work cannot be shown to be visible.
            r.work_id.as_ref().map_or(seen.is_none(), |work| {
                !choices.excluded.contains(work)
                    && seen.as_ref().is_none_or(|seen| seen.contains(work))
            })
        });
        signals
    } else {
        Vec::new()
    };
    let identities = match subject {
        DiscoverSubject::Operator => Vec::new(),
        DiscoverSubject::User(user_id) => library.list_portal_identities_for_user(*user_id).await?,
        DiscoverSubject::Portal(id) => library
            .get_portal_identity_by_id(*id)
            .await?
            .into_iter()
            .collect(),
    };
    // The users whose stored finishes, ratings and tags are the subject's
    // own: a user subject's own id (a local user may have no portal
    // identity) and the users their identities are linked to.
    let users: Vec<i64> = identities
        .iter()
        .filter_map(|i| i.user_id)
        .chain(match subject {
            DiscoverSubject::User(user_id) => Some(*user_id),
            DiscoverSubject::Operator | DiscoverSubject::Portal(_) => None,
        })
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    let stated: HashSet<&str> = states
        .iter()
        .filter(|s| users.contains(&s.user_id))
        .map(|s| s.work_id.as_str())
        .collect();
    // Works they hold on store accounts linked to them in their other
    // libraries (person records, docs/adr/person-state.md): theirs as
    // much as a book on an account linked here.
    let held_elsewhere = library.works_held_elsewhere(&users).await?;
    let library_stands_in = match choices.library_prior {
        bookclerk_library::LibraryPrior::On => true,
        bookclerk_library::LibraryPrior::Off => false,
    };
    if identities.is_empty() && stated.is_empty() && held_elsewhere.is_empty() {
        // Nothing of their own and no way to have any. Anyone but the
        // operator, whose taste the household's is, may have said the
        // library is not to stand in for them: an empty taste of their
        // own, and general discovery.
        if !library_stands_in && !matches!(subject, DiscoverSubject::Operator) {
            return Ok(SubjectTaste::nothing_of_their_own(owned));
        }
        // The household's taste: everyone's finishes, ratings and tags.
        bookclerk_library::apply_user_states(&mut household, &states, &[]);
        let mut all_listening = all_listening;
        let mut barred = disliked_works(&household);
        barred.extend(hidden.iter().cloned());
        drop_disliked(&mut household, &mut all_listening);
        // The operator compares prices as a member of every store the
        // household has an account with.
        let linked = library
            .list_accounts()
            .await?
            .into_iter()
            .map(|a| a.source.to_ascii_lowercase())
            .collect();
        let wishes = if operator {
            wished_works(&mut open_wishes.iter(), &barred)
        } else {
            Vec::new()
        };
        return Ok(SubjectTaste::household(
            household,
            all_listening,
            wishes,
            // The library's taste dates a wish by anyone's.
            wish_times(open_wishes.iter()),
            linked,
            owned,
        ));
    }

    let identity_ids: HashSet<i64> = identities.iter().map(|i| i.id).collect();
    // External user ids are provider-local, so a legacy row without an
    // identity id matches only on the (provider, external id) pair.
    let external_ids: HashSet<(&str, &str)> = identities
        .iter()
        .map(|i| (i.provider.as_str(), i.external_user_id.as_str()))
        .collect();
    let mut held: HashSet<(String, String)> = HashSet::new();
    let mut linked_sources: HashSet<String> = HashSet::new();
    for identity in &identities {
        for link in library.list_account_links(identity.id).await? {
            linked_sources.insert(link.source.to_ascii_lowercase());
            held.insert((link.plugin_key, link.account_id));
        }
    }
    let listening: Vec<ListeningSignal> = all_listening
        .iter()
        .filter(|r| match r.identity_id {
            Some(id) => identity_ids.contains(&id),
            None => external_ids.contains(&(r.provider.as_str(), r.external_user_id.as_str())),
        })
        .cloned()
        .collect();
    // Their books: those on store accounts linked to them, plus any household
    // book they have listened to (a member may listen without owning) or
    // hold state on.
    let listened: HashSet<&str> = listening
        .iter()
        .filter_map(|r| r.work_id.as_deref())
        .collect();
    // A work they finished, rated or tagged, or hold in another of their
    // libraries, is theirs too, even with no linked account here holding
    // it.
    let (mut own, mut rest): (Vec<TasteTitle>, Vec<TasteTitle>) =
        household.into_iter().partition(|b| {
            b.holders
                .iter()
                .any(|h| held.contains(&(h.plugin_key.clone(), h.account_id.clone())))
                || listened.contains(b.work_id.as_str())
                || stated.contains(b.work_id.as_str())
                || held_elsewhere.contains(&b.work_id)
        });
    // Their books are dated by their own purchases: another patron's
    // newer purchase of the same work does not make it recent for them.
    // A book on no linked account (listened or stated) carries no
    // purchase date of theirs. The household's books keep the
    // household's dates.
    // Which recordings of it they chose is told by their own accounts
    // too; a book on none of them is heard as the library holds it.
    for book in &mut own {
        let theirs: Vec<&bookclerk_library::TasteHolder> = book
            .holders
            .iter()
            .filter(|h| held.contains(&(h.plugin_key.clone(), h.account_id.clone())))
            .collect();
        let purchased_at = theirs.iter().filter_map(|h| h.purchased_at).max();
        let recordings = (!theirs.is_empty()).then(|| {
            (
                theirs.iter().filter_map(|h| h.dramatised).max(),
                theirs.iter().filter_map(|h| h.narrated).max(),
            )
        });
        book.purchased_at = purchased_at;
        if let Some((dramatised, narrated)) = recordings {
            (book.dramatised, book.narrated) = (dramatised, narrated);
        }
    }
    // The rest of the household's books carry the household's state, as
    // they do in a household taste.
    bookclerk_library::apply_user_states(&mut rest, &states, &[]);
    // Their own finishes, ratings and tags. A subject with no user (a
    // portal visitor) has none stored, so their books keep the empty
    // default (an empty user list would mean everyone's).
    if !users.is_empty() {
        bookclerk_library::apply_user_states(&mut own, &states, &users);
    }
    let own_wish = |r: &bookclerk_library::TitleRequestRecord| {
        r.identity_id.is_some_and(|id| identity_ids.contains(&id))
    };
    // What they rated low themselves: no wish of theirs for it shapes
    // the taste. Another person's low rating does not undo their wish.
    let mut barred = disliked_works(&own);
    let mut visited_work_ids = match subject {
        DiscoverSubject::User(user_id) => library.engagement_taste_visits(*user_id).await?,
        DiscoverSubject::Operator | DiscoverSubject::Portal(_) => Vec::new(),
    };
    // A wished or visited work nobody holds is no book above, so what they
    // said of it is read here: a low rating of their own counts over the
    // wish or the visit there too.
    let known: HashSet<&str> = work_ids.iter().map(String::as_str).collect();
    let unheld: std::collections::BTreeSet<String> = open_wishes
        .iter()
        .filter(|wish| own_wish(wish) && !wish.work_id.is_empty())
        .map(|wish| &wish.work_id)
        .chain(&visited_work_ids)
        .filter(|work| !known.contains(work.as_str()))
        .cloned()
        .collect();
    let unheld: Vec<String> = unheld.into_iter().collect();
    if !users.is_empty() && !unheld.is_empty() {
        barred.extend(
            library
                .user_title_states_for_works(&unheld)
                .await?
                .into_iter()
                .filter(|state| users.contains(&state.user_id))
                .filter(|state| {
                    state
                        .rating_overall
                        .is_some_and(|rating| rating > 0.0 && rating < f64::from(DISLIKED_BELOW))
                })
                .map(|state| state.work_id),
        );
    }
    barred.extend(hidden.iter().cloned());
    // Every wish of theirs that may shape the taste; only the newest few
    // are also asked of the stores.
    let wish_work_ids = wished_works(&mut open_wishes.iter().filter(|r| own_wish(r)), &barred);
    visited_work_ids.retain(|work| !barred.contains(work) && !choices.excluded.contains(work));
    // The library showed them a visited book, so one nobody holds is judged
    // by its store listings, as Discover judges it: they did not write its
    // name themselves, as they did a wish's.
    if let Some(scope) = &scope {
        let visible = library.works_visible_in(&visited_work_ids, scope).await?;
        visited_work_ids.retain(|work| visible.contains(work));
    }
    // Their wishes are dated by their own wishing alone.
    let wished_at = wish_times(open_wishes.iter().filter(|r| own_wish(r)));
    let wishes: Vec<_> = open_wishes
        .into_iter()
        .filter(own_wish)
        .filter(|wish| wish_shapes_taste(wish, &choices.excluded, &barred))
        .take(WISHLIST_SEED_LIMIT)
        .collect();
    let wish_titles: Vec<String> = wishes.iter().map(|r| r.title.clone()).collect();
    let wish_title_works: Vec<String> = wishes.iter().map(|r| r.work_id.clone()).collect();
    let wishlist: Vec<SeedTitle> = wishes
        .into_iter()
        .map(|r| {
            SeedTitle::from_wish(&r.title, r.authors, r.asin, r.isbn).wishing_for(
                &r.work_id,
                r.recording,
                r.edition_id,
            )
        })
        .collect();

    // What is known of them: their books and listens (`own` already
    // holds every book they listened to) and the works they wish for that
    // are not among those. A book they rated low is known of them too,
    // though it is no part of what they like.
    let own_works: HashSet<&str> = own.iter().map(|book| book.work_id.as_str()).collect();
    let own_signal = own.len()
        + wish_work_ids
            .iter()
            .filter(|work| !own_works.contains(work.as_str()))
            .count();
    let mut listening = listening;
    let mut all_listening = all_listening;
    drop_disliked(&mut own, &mut listening);
    drop_disliked(&mut rest, &mut all_listening);
    if own_signal == 0 && listening.is_empty() && wishlist.is_empty() && library_stands_in {
        // Nothing of their own yet: the whole household's taste, listening
        // included, as for a subject with no identity.
        let mut household = own;
        household.extend(rest);
        return Ok(SubjectTaste::household(
            household,
            all_listening,
            // They have no wish of their own, and another patron's is
            // not theirs.
            Vec::new(),
            HashMap::new(),
            linked_sources,
            owned,
        ));
    }
    let mut books = own;
    let mut weights = TasteWeights::new();
    // The household's listening to the blended books blends in with
    // them, at their weight. The subject's own rows are for books in
    // `own`, which carry no weight, so they still count in full.
    let blended: HashSet<&str> = rest.iter().map(|book| book.work_id.as_str()).collect();
    let rest_listening: Vec<ListeningSignal> = all_listening
        .into_iter()
        .filter(|r| r.work_id.as_deref().is_some_and(|u| blended.contains(u)))
        .collect();
    // What the household's books weigh together as seeds, listening
    // included: the bound is on that.
    let mass: f64 = crate::recommend::seed_weights(&rest, &TasteWeights::new(), &rest_listening)
        .values()
        .sum();
    let blend = household_book_weight(own_signal, mass);
    if library_stands_in && blend > 0.0 {
        for book in rest {
            weights.insert(book.work_id.clone(), blend);
            books.push(book);
        }
        listening.extend(rest_listening);
    }
    Ok(SubjectTaste {
        scope: SeedScope::Own,
        books,
        weights,
        listening,
        wishlist,
        wish_titles,
        wish_title_works,
        wish_work_ids,
        wished_at,
        visited_work_ids,
        linked_sources,
        owned,
        chosen_languages: None,
    })
}

/// What one candidate fetch did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FetchReport {
    /// Seeds the subject's taste offered (books, then wishlist titles).
    pub seeds: usize,
    /// Stores whose answers were stored.
    pub stores_saved: usize,
    /// Candidates stored across those stores.
    pub candidates: usize,
    /// Stores whose fetch failed outright, by plugin id.
    pub stores_failed: Vec<String>,
    /// Candidates that carry a price from the fetch, across stores.
    pub priced: usize,
}

/// Fetches one subject's storefront candidates and stores them store by store.
///
/// Every deployed storefront is asked, whether or not the subject has an
/// account there. Stores run concurrently; within a store each seed's call
/// has [`STORE_CALL_TIMEOUT`], each store stops starting calls after
/// [`STORE_FETCH_DEADLINE`], and the store's share of
/// `opts.storefront_max_remote_calls` bounds how many calls it makes. A
/// store's rows replace its previous rows only when it finishes, so a store
/// that fails keeps what it returned last time.
///
/// # Arguments
///
/// * `library` - Library store (taste, cache, candidate rows).
/// * `registry` - The deployed storefronts.
/// * `subject` - Whose candidates to fetch.
/// * `opts` - Seed limit, call budget, region and series-set filter.
///
/// # Errors
///
/// Returns a library error from loading the taste. Store failures are
/// reported in [`FetchReport::stores_failed`], not as errors.
pub async fn fetch_subject_candidates(
    library: &LibraryStore,
    registry: &SourceRegistry,
    subject: &DiscoverSubject,
    opts: &RecommendOptions,
) -> Result<FetchReport> {
    fetch_allocated_subject_candidates(library, registry, subject, opts, None).await
}

/// Fetches a subject with the caller's durable allowance for each store.
/// Synchronous callers can omit the plan to divide their in-process limit.
///
/// # Errors
///
/// Returns a library error when reading taste or saving candidates fails.
pub async fn fetch_allocated_subject_candidates(
    library: &LibraryStore,
    registry: &SourceRegistry,
    subject: &DiscoverSubject,
    opts: &RecommendOptions,
    plan: Option<(Option<&str>, &std::collections::BTreeMap<String, usize>)>,
) -> Result<FetchReport> {
    let fenced = FencedTaste::load(library, subject, opts).await?;
    // The ranking that follows reads the taste from here instead of the
    // library.
    let (taste, stored, _) = store_taste(library, subject, fenced, opts).await?;
    let owned = &taste.owned;
    let seeds = taste.store_seeds(opts, stored.profile.as_ref());
    // A thin taste browses the starter genres too, so a new library still
    // gets shelves; the stores' call budget decides how many.
    let starter: Vec<String> = if seeds.len() < STARTER_GENRE_MIN_SEEDS {
        STARTER_GENRES.iter().map(|g| (*g).to_string()).collect()
    } else {
        Vec::new()
    };
    // Every taste also browses the genres it leans to, so a store's shelf
    // is not only what the store relates to single books.
    let genres = taste_genres(&seeds);
    // Every genre this fetch browses; a stored title browsed for any other
    // genre is not kept.
    let browsed: Vec<String> = starter.iter().chain(&genres).cloned().collect();
    let mut report = FetchReport {
        seeds: seeds.len(),
        ..FetchReport::default()
    };
    let stores = registry.all();
    if stores.is_empty() {
        library.mark_discover_fetch(subject, Utc::now()).await?;
        return Ok(report);
    }
    let followed = std::sync::Arc::new(followed_listings(library, subject).await);
    let total = opts.storefront_max_remote_calls;
    let base = total / stores.len();
    let extra = total % stores.len();

    let mut tasks: JoinSet<(String, String, String, StoreFetch, usize)> = JoinSet::new();
    for (index, source) in stores.into_iter().enumerate() {
        // Split the total budget so the stores together never exceed it; a
        // store whose share is zero is not asked and keeps its stored rows.
        let store_id = store_key(source.as_ref()).to_string();
        let per_store = plan.map_or(base + usize::from(index < extra), |(_, plan)| {
            plan.get(&store_id).copied().unwrap_or(0)
        });
        let fetch_id = plan.and_then(|(id, _)| id.map(str::to_string));
        if per_store == 0 {
            // Not asked, but the follows were read afresh: a stored row a
            // follow brought may name one since removed.
            if let Some(followed) = followed.as_deref() {
                let key = CandidateStore {
                    key: &store_id,
                    source: source.id(),
                };
                let listed = store_followed(followed, source.plugin_key(), &opts.region);
                refresh_follow_origins(library, subject, key, taste.scope, &listed).await?;
            }
            continue;
        }
        let seeds = seeds.clone();
        let starter = starter.clone();
        let genres = genres.clone();
        let followed = followed.clone();
        let library = library.clone();
        let region = opts.region.clone();
        let exclude_sets = opts.exclude_graphicaudio_series_sets;
        tasks.spawn_traced(async move {
            let id = source.id().to_string();
            let plugin_key = source.plugin_key().to_string();
            let allowance = fetch_id.as_deref().map(|fetch_id| CallAllowance {
                fetch_id,
                store_id: &store_id,
                calls: per_store,
            });
            let mut fetched = fetch_one_store(
                &library,
                source.as_ref(),
                &FetchPlan {
                    seeds: &seeds,
                    taste_genres: &genres,
                    starter_genres: &starter,
                    region: &region,
                    budget: per_store,
                    allowance,
                    exclude_series_sets: exclude_sets,
                    followed: followed.as_deref(),
                },
            )
            .await;
            let priced = if fetched.answered {
                price_candidates(
                    &library,
                    source.as_ref(),
                    &mut fetched.candidates,
                    &region,
                    allowance,
                )
                .await
            } else {
                0
            };
            (id, plugin_key, store_id, fetched, priced)
        });
    }
    while let Some(joined) = tasks.join_next().await {
        let Ok((store, plugin_key, store_id, fetched, priced)) = joined else {
            tracing::warn!("a discover store fetch task stopped before it finished");
            continue;
        };
        if !fetched.answered {
            report.stores_failed.push(store.clone());
            // A stored row a follow brought may name a follow since
            // removed; with the follows read afresh, such rows are
            // rewritten below, keeping the rest of the store's rows.
            let stale_follows = followed.is_some()
                && library
                    .list_discover_candidates(subject)
                    .await?
                    .iter()
                    .any(|c| c.store_key == store_id && from_a_follow(&c.origin));
            if !stale_follows {
                // The store's earlier rows stay, except titles browsed for
                // a genre this fetch no longer browses (a starter genre
                // once the taste filled in): those would keep their shelf
                // forever. The pool fills no genre here either: it holds
                // what stores answered, so the next fetch this store
                // answers finds the same listings.
                prune_unbrowsed_genres(library, subject, &store_id, &browsed).await?;
                continue;
            }
        }
        report.priced += priced;
        // One row per listing (the first seed that found it explains it,
        // also when a browsed genre found it before that seed did, and a
        // follow that found it too joins its origin, so the title
        // still counts as followed), leaving out titles the library holds.
        // Merging editions of one work across stores is the ranking's job.
        let mut seen: HashMap<String, usize> = HashMap::new();
        let mut rows: Vec<CandidateRef> = Vec::new();
        for p in fetched.candidates.into_iter().filter(|p| {
            !candidate_is_owned(&p.candidate, &owned.asins, &owned.isbns, &owned.products)
        }) {
            if let Some(&at) = seen.get(&p.listing_id) {
                if let Some(row) = rows.get_mut(at) {
                    join_follow_origin(&mut row.origin, &p.candidate.origin);
                    join_seed(row, p.candidate.seed_title, p.candidate.seed_categories);
                }
                continue;
            }
            seen.insert(p.listing_id.clone(), rows.len());
            rows.push(CandidateRef {
                listing_id: p.listing_id,
                origin: p.candidate.origin,
                seed_title: p.candidate.seed_title,
                seed_categories: p.candidate.seed_categories,
                starter_genre: p.candidate.starter_genre,
            });
        }
        // `None` when the pool could not be read: what it brought before
        // stays then.
        let filled = pooled_genre_rows(
            library,
            &GenreFill {
                store: &store,
                plugin_key: &plugin_key,
                region: &opts.region,
                genres: &genres,
                languages: &stored.languages,
                exclude_series_sets: opts.exclude_graphicaudio_series_sets,
            },
            owned,
        )
        .await;
        let answered = fetched.complete && fetched.answered;
        if !answered || filled.is_none() {
            // An incomplete answer can omit titles saved by an earlier
            // attempt. Keep those rows until a complete fetch replaces them,
            // without what a follow brought: this fetch read the follows
            // afresh, so a kept follow part could name one since removed.
            // A pool that could not be read keeps what it brought before.
            let kept: Vec<CandidateRef> = library
                .list_discover_candidates(subject)
                .await?
                .into_iter()
                .filter(|c| c.store_key == store_id)
                .filter(|c| still_browsed(c.starter_genre.as_deref(), &browsed))
                .filter_map(|mut c| {
                    if followed.is_some() {
                        c.origin = without_follow_origin(&c.origin)?;
                    }
                    c.origin = kept_origin(&c.origin, answered, filled.is_some())?;
                    Some(c)
                })
                .filter(|c| {
                    // A listing this fetch found again keeps the kept row's
                    // other origins beside its fresh one.
                    let Some(&at) = seen.get(&c.listing.id) else {
                        return true;
                    };
                    if let Some(row) = rows.get_mut(at) {
                        join_other_origin(&mut row.origin, &c.origin);
                        join_seed(row, c.seed_title.clone(), c.seed_categories.clone());
                    }
                    false
                })
                .map(|c| CandidateRef {
                    listing_id: c.listing.id,
                    origin: c.origin,
                    seed_title: c.seed_title,
                    seed_categories: c.seed_categories,
                    starter_genre: c.starter_genre,
                })
                .collect();
            rows.extend(kept);
        }
        add_genre_rows(&mut rows, filled.unwrap_or_default());
        let key = CandidateStore {
            key: &store_id,
            source: &store,
        };
        library
            .replace_discover_candidates(subject, key, taste.scope, &rows)
            .await?;
        report.stores_saved += 1;
        report.candidates += rows.len();
    }
    report.stores_failed.sort();
    library.mark_discover_fetch(subject, Utc::now()).await?;
    tracing::info!(
        subject = %subject.key(),
        scope = taste.scope.as_str(),
        seeds = report.seeds,
        stores = report.stores_saved,
        candidates = report.candidates,
        priced = report.priced,
        failed = ?report.stores_failed,
        "stored discover candidates"
    );
    Ok(report)
}

/// True when a stored candidate browsed for `genre` (`None`: found by a
/// seed or a deal) may stay: its genre is one of `browsed`, compared
/// ignoring ASCII case.
fn still_browsed(genre: Option<&str>, browsed: &[String]) -> bool {
    genre.is_none_or(|genre| browsed.iter().any(|b| b.eq_ignore_ascii_case(genre)))
}

/// Drops a store's stored candidates that were browsed for a genre the
/// current fetch no longer browses, keeping the rest as stored (their seed
/// scope included), when the store did not answer this time.
///
/// # Arguments
///
/// * `store_id` - The store's candidate key.
/// * `browsed` - The genres the fetch browses.
///
/// # Errors
///
/// Returns the library error from reading or deleting the rows.
async fn prune_unbrowsed_genres(
    library: &LibraryStore,
    subject: &DiscoverSubject,
    store_id: &str,
    browsed: &[String],
) -> Result<()> {
    let mut obsolete: Vec<String> = library
        .list_discover_candidates(subject)
        .await?
        .into_iter()
        .filter(|c| c.store_key == store_id)
        .filter_map(|c| c.starter_genre)
        .filter(|genre| !still_browsed(Some(genre), browsed))
        .collect();
    obsolete.sort();
    obsolete.dedup();
    if obsolete.is_empty() {
        return Ok(());
    }
    library
        .forget_discover_candidates_of_genres(subject, store_id, &obsolete)
        .await?;
    Ok(())
}

/// Prices one store's candidates, so cards show a price before any live
/// lookup.
///
/// A candidate whose listing has a current `non_member` offer in the pool
/// (quoted in the last day by any subject's fetch) is
/// already priced. The rest, up to [`PRICE_PRECOMPUTE_LIMIT`] distinct
/// titles, go in one `purchase_hints` call, and the answers are stored as
/// the listings' offers: the price someone without an account pays as
/// `non_member`, a member price as `member`. A store paused for rate
/// limiting is not asked; one that asks to slow down is paused for live
/// lookups too. A failure or timeout leaves the rest unpriced.
///
/// # Returns
///
/// How many candidates carry a price from this pass.
async fn price_candidates(
    library: &LibraryStore,
    source: &dyn ContentSource,
    candidates: &mut [PooledCandidate],
    region: &str,
    allowance: Option<CallAllowance<'_>>,
) -> usize {
    let id = source.id().to_string();
    let now = Utc::now();
    let mut priced = candidates
        .iter()
        .filter(|p| p.candidate.price_cents.is_some())
        .count();
    // One question per listing: seeds that found the same title share it.
    let mut asked = HashSet::new();
    let unpriced: Vec<usize> = candidates
        .iter()
        .enumerate()
        .filter(|(_, p)| {
            p.candidate.price_cents.is_none() && !p.candidate.product_id.trim().is_empty()
        })
        .filter(|(_, p)| asked.insert(p.listing_id.clone()))
        .map(|(i, _)| i)
        .take(PRICE_PRECOMPUTE_LIMIT)
        .collect();
    if unpriced.is_empty() || crate::purchase::store_breaker_open(&id, std::time::Instant::now()) {
        return priced;
    }
    // A ContentSource may implement batch pricing as one request per title.
    // Charge each admitted title so that fallback also obeys the fetch cap.
    let unpriced = if let Some(allowance) = allowance {
        let mut admitted = Vec::new();
        for i in unpriced {
            if allowance
                .reserve(library, &format!("price:{}", candidates[i].listing_id))
                .await
            {
                admitted.push(i);
                continue;
            }
            // A lost attempt may have reserved this listing before pricing
            // started. A fresh listing can still use a different free slot.
            match library
                .discover_call_allowance_remaining(
                    allowance.fetch_id,
                    allowance.store_id,
                    allowance.calls,
                )
                .await
            {
                Ok(true) => continue,
                Ok(false) => break,
                Err(err) => {
                    tracing::warn!(error = %err, store = allowance.store_id, "could not read the remaining price allowance");
                    break;
                }
            }
        }
        if admitted.is_empty() {
            return priced;
        }
        admitted
    } else {
        unpriced
    };
    let opts: Vec<PurchaseHintOpts> = unpriced
        .iter()
        .map(|&i| {
            let c = &candidates[i].candidate;
            PurchaseHintOpts {
                product_id: Some(c.product_id.clone()),
                title: Some(c.title.clone()),
                authors: c.authors.clone(),
                asin: c.asin.clone(),
                isbn: c.isbn.clone(),
                region: region.to_string(),
                with_price: true,
                lookup: PriceLookup::Unspecified,
            }
        })
        .collect();
    let answers = match tokio::time::timeout(STORE_CALL_TIMEOUT, source.purchase_hints(&opts)).await
    {
        Ok(Ok(answers)) => answers,
        Ok(Err(SourceError::RateLimited(wait))) => {
            crate::purchase::note_store_rate_limit(&id, wait, std::time::Instant::now());
            return priced;
        }
        Ok(Err(err)) => {
            tracing::debug!(store = %id, error = %err, "candidate pricing failed");
            return priced;
        }
        Err(_) => {
            tracing::debug!(store = %id, "candidate pricing timed out");
            return priced;
        }
    };
    let mut offers = Vec::new();
    for (&i, answer) in unpriced.iter().zip(answers) {
        let Some(hint) = answer else { continue };
        let listing_id = candidates[i].listing_id.clone();
        let quoted = crate::stored_prices::offers_of_hint(&hint, now);
        // The list price: what someone without an account there pays.
        if let Some(non_member) = quoted
            .iter()
            .find(|offer| offer.audience == OfferAudience::NonMember)
            .filter(|offer| offer.price_cents.is_some() || offer.price_label.is_some())
        {
            for p in candidates.iter_mut().filter(|p| p.listing_id == listing_id) {
                p.candidate.price_cents = non_member.price_cents;
                p.candidate.price_label.clone_from(&non_member.price_label);
                p.candidate.currency.clone_from(&non_member.currency);
                priced += 1;
            }
        }
        offers.extend(quoted.into_iter().map(|offer| (listing_id.clone(), offer)));
    }
    if let Err(err) = library.record_listing_offers(&offers).await {
        tracing::debug!(store = %id, error = %err, "candidate price write failed");
    }
    priced
}

/// Alternates book and wishlist seeds, so a store's call budget reaches
/// both kinds even when it runs out before the end of the list.
///
/// # Returns
///
/// Every seed of both lists: a book seed, then a wish seed, and so on, with
/// the longer list's remainder at the end.
fn interleave_seeds(books: Vec<SeedTitle>, wishes: Vec<SeedTitle>) -> Vec<SeedTitle> {
    let mut out = Vec::with_capacity(books.len() + wishes.len());
    let mut books = books.into_iter();
    let mut wishes = wishes.into_iter();
    loop {
        match (books.next(), wishes.next()) {
            (None, None) => break,
            (book, wish) => out.extend(book.into_iter().chain(wish)),
        }
    }
    out
}

/// What one store is asked in a fetch.
#[derive(Debug, Clone, Copy)]
struct FetchPlan<'a> {
    /// The subject's seeds, in the order they are asked about.
    seeds: &'a [SeedTitle],
    /// The genres the taste leans to ([`taste_genres`]).
    taste_genres: &'a [String],
    /// The starter genres of a thin taste; empty otherwise.
    starter_genres: &'a [String],
    /// Storefront region code.
    region: &'a str,
    /// Most calls the store is asked.
    budget: usize,
    /// Durable reservation for uncached requests from a scheduled fetch.
    allowance: Option<CallAllowance<'a>>,
    /// Whether GraphicAudio series sets are dropped.
    exclude_series_sets: bool,
    /// Pool listings of the series and people the subject follows; each
    /// store adds its own as candidates, at no call. `None` when the
    /// follows could not be read.
    followed: Option<&'a [FollowedListing]>,
}

/// Asks one store for its feeds (or, if it publishes none, its deals),
/// then about each seed and for each genre in the order of
/// [`planned_asks`], making at most `budget` calls to the store.
///
/// An answer the store-call cache already holds costs no call, so it never
/// uses up the budget: a person's new wishes are asked about on top of the
/// books whose answers are cached, instead of pushing those books' titles
/// off the shelves.
///
/// # Returns
///
/// A [`StoreFetch`]: the store's candidates with their pool listings,
/// whether any call returned a title, and whether every answer was stored
/// whole.
async fn fetch_one_store(
    library: &LibraryStore,
    source: &dyn ContentSource,
    plan: &FetchPlan<'_>,
) -> StoreFetch {
    let FetchPlan {
        seeds,
        taste_genres,
        starter_genres,
        region,
        budget,
        allowance,
        exclude_series_sets,
        followed,
    } = *plan;
    let id = source.id().to_string();
    // Answers are cached per instance: two instances of one storefront can
    // use other accounts or marketplaces.
    let key = store_key(source);
    let store = StoreRef {
        allowance,
        id: &id,
        plugin_key: source.plugin_key(),
        region,
    };
    let mut out = Vec::new();
    let mut calls = 0usize;
    let mut answered = 0usize;
    let mut complete = true;
    // Deals first: one call, and they fill the deals shelf whatever the seeds.
    if budget == 0 {
        return StoreFetch {
            candidates: out,
            answered: false,
            complete,
        };
    }
    let deal_key = call_key(key, "deals", &[]);
    let seed_key = |s: &bookclerk_source::ExpandSeed| {
        call_key(
            key,
            "expand",
            &[
                &s.source,
                &s.product_id,
                &s.title,
                s.authors.as_deref().unwrap_or(""),
                s.narrators.as_deref().unwrap_or(""),
                s.series.as_deref().unwrap_or(""),
                s.series_asin.as_deref().unwrap_or(""),
                s.asin.as_deref().unwrap_or(""),
                s.isbn.as_deref().unwrap_or(""),
                &s.region,
            ],
        )
    };
    let starter_key = |genre: &str| call_key(key, "starter", &[genre, region]);
    // Every call this fetch may make, in the order they are made: their
    // cached answers are read together up front instead of one by one.
    // Cached answers cost no store call, so every key is read, not only
    // those the budget reaches.
    let asks = planned_asks(seeds, taste_genres, starter_genres);
    // The deadline covers every new store call of this fetch, the feeds
    // included.
    let started = std::time::Instant::now();
    // The ranked lists the store publishes, each one cached answer. Naming
    // them may cost a call, made before the others.
    let (feeds, listed, feeds_known) = if source.answers_feeds() {
        store_feed_list(
            library,
            store.allowance,
            source,
            key,
            region,
            budget.saturating_sub(calls),
        )
        .await
    } else {
        (Vec::new(), false, true)
    };
    calls += usize::from(listed);
    complete &= feeds_known;
    // The audio editions of other stores' work recommendations (a
    // bestseller list's print entries), asked of a store that looks any
    // ISBN up.
    let isbn_asks = if source.answers_catalog_detail_by_isbn() {
        feed_isbn_asks(library, region).await
    } else {
        Vec::new()
    };
    let isbn_key = |isbn: &str| call_key(key, "isbn", &[isbn, region]);
    let isbn_keys: Vec<String> = isbn_asks.iter().map(|ask| isbn_key(&ask.isbn)).collect();
    let planned: Vec<String> = std::iter::once(deal_key.clone())
        .chain(feeds.iter().map(|feed| feed.call_key.clone()))
        .chain(isbn_keys.iter().cloned())
        .chain(asks.iter().map(|ask| match ask {
            Ask::Seed(seed) => seed_key(&seed.seed),
            Ask::Genre(genre) => starter_key(genre),
        }))
        .collect();
    let mut cache = AnswerCache::read(library, &id, &planned).await;
    // A seed whose related list the catalog fill read lately is answered
    // from the pool: its related titles and its series at this store. The
    // budget then goes to seeds the pool knows nothing about yet.
    pool_edges(library, source, region, seeds, &seed_key, &mut cache).await;
    // Compilations repeat books sold on their own, so shelves leave them
    // out (search still lists them).
    let keep = |p: &PooledCandidate| {
        sold_alone(
            &id,
            &p.candidate.title,
            p.candidate.subtitle.as_deref(),
            exclude_series_sets,
        )
    };
    // A store that publishes feeds publishes its deals as one; `listDeals`
    // is asked only of the others.
    if !source.answers_feeds() {
        let (answer, asked) = cached_or_call(
            library,
            &store,
            &mut cache,
            &deal_key,
            STORE_CALL_TIMEOUT,
            || source.list_deals(32),
        )
        .await;
        calls += usize::from(asked);
        if let Some(answer) = answer {
            complete &= answer.complete;
            let hits = answer.candidates;
            answered += usize::from(!hits.is_empty());
            out.extend(hits.into_iter().filter(|p| keep(p)));
        }
    }
    // A feed that changes less often than daily keeps its last answer
    // for as long as it declared.
    for feed in &feeds {
        let age = feed_refresh_age(feed);
        if age > STORE_CALL_MAX_AGE && !cache.holds(&feed.call_key) {
            cache
                .adopt(library, std::slice::from_ref(&feed.call_key), age)
                .await;
        }
    }
    // Each feed's entries, in rank order. A cached answer costs no call.
    for feed in &feeds {
        let can_ask = calls < budget && started.elapsed() < STORE_FETCH_DEADLINE;
        if !can_ask && !cache.holds(&feed.call_key) {
            // A feed the budget or the deadline left unread keeps the
            // fetch incomplete, so its saved candidates stay.
            complete = false;
            continue;
        }
        // Every page is a call: the feed reads no more pages than the
        // budget has room for (one at least, as for any call).
        let room = budget.saturating_sub(calls).clamp(1, FEED_MAX_PAGES);
        let pages = std::sync::atomic::AtomicUsize::new(0);
        // Whether the read reached the feed's end (or its entry cap), and
        // whether it found no audio entries there.
        let finished = std::sync::atomic::AtomicBool::new(false);
        let emptied = std::sync::atomic::AtomicBool::new(false);
        let deadline = started + STORE_FETCH_DEADLINE;
        // Each page has its own STORE_CALL_TIMEOUT and starts only before
        // the deadline, so the read as a whole ends within the time left
        // plus one call.
        let read_timeout =
            deadline.saturating_duration_since(std::time::Instant::now()) + STORE_CALL_TIMEOUT;
        let (answer, asked) = cached_or_call(
            library,
            &store,
            &mut cache,
            &feed.call_key,
            read_timeout,
            || async {
                let read = read_feed_hits(
                    library,
                    store.allowance,
                    source,
                    feed,
                    room,
                    deadline,
                    &pages,
                )
                .await;
                let read = read?;
                finished.store(read.finished, std::sync::atomic::Ordering::Relaxed);
                // The list's print and ebook entries are work
                // recommendations: recorded with the answer, their ISBNs
                // queued for the edition lookup. A failed write costs only
                // those entries until the next read.
                if read.finished {
                    if let Err(err) = library
                        .replace_store_feed_works(&feed.call_key, &read.works, Utc::now())
                        .await
                    {
                        tracing::debug!(store = %id, error = %err, "feed works write failed");
                    }
                }
                emptied.store(read.hits.is_empty(), std::sync::atomic::Ordering::Relaxed);
                // A read stopped before its end is no answer: storing its
                // prefix would replace the whole list for the feed's
                // refresh interval. It is asked again on a later fetch.
                if read.finished {
                    Ok(read.hits)
                } else {
                    Err(bookclerk_source::SourceError::api(
                        "feed read stopped before its end",
                    ))
                }
            },
        )
        .await;
        calls += if asked {
            pages.load(std::sync::atomic::Ordering::Relaxed).max(1)
        } else {
            0
        };
        let finished = finished.load(std::sync::atomic::Ordering::Relaxed);
        // A feed the store answered to its end with no entries is empty
        // now: its stored entries give way to an empty answer, so the shelf
        // goes instead of showing the old list until it ages out.
        if asked && finished && emptied.load(std::sync::atomic::Ordering::Relaxed) {
            if let Err(err) = library
                .put_discover_store_call(&feed.call_key, &id, StoreCallKind::Daily, &[])
                .await
            {
                tracing::debug!(store = %id, error = %err, "empty feed cache write failed");
                complete = false;
            }
        }
        match answer {
            Some(answer) => {
                complete &= answer.complete;
                let hits = answer.candidates;
                answered += usize::from(!hits.is_empty());
                out.extend(hits.into_iter().filter(|p| keep(p)));
            }
            // A feed the store failed to read (any page), or whose read the
            // budget, the allowance or the deadline stopped before its end,
            // leaves this fetch incomplete, so the feed's saved candidates stay until a read
            // succeeds instead of giving way to the other answers.
            None if asked => complete = false,
            None => {}
        }
    }
    // What an ISBN names at a store rarely changes, so its answer is kept
    // for ISBN_ANSWER_MAX_AGE: each fetch then spends its calls on the
    // ISBNs further down the lists instead of the leading ones again.
    let older: Vec<String> = isbn_keys
        .iter()
        .filter(|key| !cache.holds(key))
        .cloned()
        .collect();
    cache.adopt(library, &older, ISBN_ANSWER_MAX_AGE).await;
    let mut older: HashSet<String> = older.into_iter().filter(|key| cache.holds(key)).collect();
    // An ISBN the store did not sell some days ago may be on sale by now:
    // those are asked about again, after the ones never asked about.
    let again = cache
        .drop_empty(library, &older, EMPTY_ISBN_ANSWER_MAX_AGE)
        .await;
    older.retain(|key| !again.contains(key));
    let (repeats, firsts): (Vec<_>, Vec<_>) = isbn_asks
        .iter()
        .zip(&isbn_keys)
        .partition(|(_, key)| again.contains(*key));
    // Listings known from earlier days. They go after what the store
    // answers for this subject's seeds, so those keep their own reason and
    // come first when prices are asked for.
    let mut older_hits: Vec<PooledCandidate> = Vec::new();
    // The work recommendations' audio editions, best rank first. A cached
    // answer costs no call; at most FEED_ISBN_CALLS new ones are made.
    let mut isbn_calls = 0usize;
    for (ask, ask_key) in firsts.into_iter().chain(repeats) {
        let can_ask = calls < budget
            && isbn_calls < FEED_ISBN_CALLS
            && started.elapsed() < STORE_FETCH_DEADLINE;
        if !can_ask && !cache.holds(ask_key) {
            continue;
        }
        let (answer, asked) = cached_or_call_as(
            library,
            &store,
            &mut cache,
            CallSlot {
                key: ask_key,
                kind: StoreCallKind::EditionLookup,
            },
            STORE_CALL_TIMEOUT,
            || async {
                let found = source.catalog_detail_by_isbn(&ask.isbn).await?;
                Ok(found
                    .into_iter()
                    .filter(|hit| hit.media_kind == bookclerk_source::records::MediaKind::Audio)
                    .collect())
            },
        )
        .await;
        calls += usize::from(asked);
        isbn_calls += usize::from(asked);
        let Some(answer) = answer else {
            // A call that failed or timed out keeps the fetch incomplete,
            // so the subject's saved candidates stay.
            if asked {
                complete = false;
            }
            continue;
        };
        // An answer whose pooling or cache write fell short keeps the
        // fetch incomplete, so the subject's saved candidates stay.
        complete &= answer.complete;
        let hits = answer.candidates;
        // A store that does not sell the ISBN answers nothing: that answer
        // is kept like any other, so the store is not asked again until it
        // ages out.
        if asked && answer.complete && hits.is_empty() {
            if let Err(err) = library
                .put_discover_store_call(ask_key, &id, StoreCallKind::EditionLookup, &[])
                .await
            {
                tracing::debug!(store = %id, error = %err, "empty ISBN answer write failed");
            }
        }
        // The list and rank are today's, whenever the ISBN was asked about.
        let hits = hits.into_iter().filter(|p| keep(p)).map(|mut p| {
            p.candidate.origin = feed_origin(&ask.title);
            p.candidate.store_rank = Some(ask.rank);
            p
        });
        if older.contains(ask_key) {
            older_hits.extend(hits);
        } else {
            let before = out.len();
            out.extend(hits);
            answered += usize::from(out.len() > before);
        }
    }
    // What the subject follows, from the pool: no store call, and the
    // catalog fill keeps those listings current.
    let now = Utc::now();
    let mut follows_answered = false;
    for f in store_followed(followed.unwrap_or_default(), source.plugin_key(), region) {
        let mut candidate = crate::pool::candidate_from_listing(&id, &f.listing, now);
        candidate.origin.clone_from(&f.origin);
        let pooled = PooledCandidate {
            listing_id: f.listing.id.clone(),
            candidate,
        };
        if keep(&pooled) {
            follows_answered = true;
            out.push(pooled);
        }
    }
    for ask in asks {
        let key = match ask {
            Ask::Seed(seed) => seed_key(&seed.seed),
            Ask::Genre(genre) => starter_key(genre),
        };
        // A cached answer is still read once the budget or the deadline is
        // spent; only a new store call is not made.
        let can_ask = calls < budget && started.elapsed() < STORE_FETCH_DEADLINE;
        if !can_ask && !cache.holds(&key) {
            continue;
        }
        let (answer, asked) = match ask {
            Ask::Seed(seed) => {
                cached_or_call(
                    library,
                    &store,
                    &mut cache,
                    &key,
                    STORE_CALL_TIMEOUT,
                    || source.expand_candidates(&seed.seed, 24),
                )
                .await
            }
            Ask::Genre(genre) => {
                let search = CatalogSearchOpts {
                    query: genre.to_string(),
                    region: region.to_string(),
                    limit: STARTER_GENRE_HITS,
                    page: 1,
                    sort: CatalogSearchSort::Popularity,
                    field: Some(CatalogSearchField::Genre),
                    language: None,
                };
                cached_or_call(
                    library,
                    &store,
                    &mut cache,
                    &key,
                    STORE_CALL_TIMEOUT,
                    || source.search_catalog(&search),
                )
                .await
            }
        };
        calls += usize::from(asked);
        let Some(answer) = answer else { continue };
        complete &= answer.complete;
        let hits = answer.candidates;
        answered += usize::from(!hits.is_empty());
        for mut p in hits.into_iter().filter(|p| keep(p)) {
            match ask {
                Ask::Seed(seed) => p.candidate = apply_seed_title(p.candidate, seed),
                Ask::Genre(genre) => {
                    p.candidate.starter_genre = Some(genre.to_string());
                    if p.candidate.origin.is_empty() {
                        p.candidate.origin = format!("{id} popular in {genre}");
                    }
                }
            }
            out.push(p);
        }
    }
    let older_answered = !older_hits.is_empty();
    out.extend(older_hits);
    // Only store calls count here; the follows and the ISBN answers of
    // earlier days are no answer from the store itself now. A plugin's
    // failed call can read as an empty answer, so neither proves that the
    // store works.
    let remote_answered = answered > 0;
    StoreFetch {
        candidates: out,
        answered: remote_answered || older_answered || follows_answered,
        // Those alone are no full answer: a store whose calls all failed
        // keeps its earlier candidates beside them.
        complete: complete && remote_answered,
    }
}

/// Most entries of one feed the store fetch reads.
pub const FEED_MAX_ENTRIES: usize = 100;

/// Most `readFeed` pages the store fetch reads for one feed.
pub(crate) const FEED_MAX_PAGES: usize = 5;

/// The origin a feed entry's candidate carries: the list it is on.
fn feed_origin(title: &str) -> String {
    format!("on {title}")
}

/// Most new ISBN lookups one store fetch makes for the audio editions of
/// work recommendations; the rest are asked on later fetches.
const FEED_ISBN_CALLS: usize = 12;

/// How long a store's answer about one ISBN is reused: 30 days. At
/// [`FEED_ISBN_CALLS`] a day that is longer than asking about all of
/// [`FEED_ISBN_MAX`] takes, so every ISBN is reached before the first is
/// asked about again. Prices are not held this long: a listing's price
/// counts for a day ([`crate::pool::OFFER_MAX_AGE`]) and is then asked
/// again. The prune keeps these answers for [`FEED_CALL_MAX_AGE`], which
/// is longer (checked in a test).
const ISBN_ANSWER_MAX_AGE: chrono::Duration = chrono::Duration::days(30);

/// How long a store's answer that it does not sell an ISBN is reused
/// before it is asked again, once every ISBN has been asked about: 3 days,
/// so an audiobook that goes on sale after its book is found while the book
/// is still on the list.
const EMPTY_ISBN_ANSWER_MAX_AGE: chrono::Duration = chrono::Duration::days(3);

/// Most audio ISBNs of work recommendations one store fetch considers.
const FEED_ISBN_MAX: usize = 200;

/// One audio ISBN of a work recommendation, with the best rank of the
/// entries it is an edition of.
#[derive(Debug, Clone, PartialEq, Eq)]
struct FeedIsbn {
    /// The audio edition's ISBN-13.
    isbn: String,
    /// The best rank on a list of an entry it is an edition of.
    rank: u32,
    /// That list's title, the candidate's origin.
    title: String,
}

/// The audio ISBNs the edition lookup found for the print and ebook
/// entries of every store's feeds in `region`, best rank first, at most
/// [`FEED_ISBN_MAX`]. A failed read gives none, which costs only those
/// candidates.
async fn feed_isbn_asks(library: &LibraryStore, region: &str) -> Vec<FeedIsbn> {
    let feeds = match library.store_feeds(region).await {
        Ok(feeds) => feeds,
        Err(err) => {
            tracing::debug!(error = %err, "store feeds read failed");
            return Vec::new();
        }
    };
    let titles: HashMap<&str, &str> = feeds
        .iter()
        .map(|f| (f.call_key.as_str(), f.title.as_str()))
        .collect();
    let keys: Vec<String> = feeds.iter().map(|f| f.call_key.clone()).collect();
    let works = match library.store_feed_works(&keys).await {
        Ok(works) => works,
        Err(err) => {
            tracing::debug!(error = %err, "feed works read failed");
            return Vec::new();
        }
    };
    let mut best: HashMap<String, FeedIsbn> = HashMap::new();
    for work in &works {
        let Some(title) = titles.get(work.call_key.as_str()) else {
            continue;
        };
        for isbn in &work.audio_isbns {
            let ask = FeedIsbn {
                isbn: isbn.clone(),
                rank: work.entry.rank,
                title: (*title).to_string(),
            };
            match best.get(isbn) {
                Some(have) if have.rank <= ask.rank => {}
                _ => {
                    best.insert(isbn.clone(), ask);
                }
            }
        }
    }
    let mut out: Vec<FeedIsbn> = best.into_values().collect();
    out.sort_by(|a, b| (a.rank, &a.isbn).cmp(&(b.rank, &b.isbn)));
    out.truncate(FEED_ISBN_MAX);
    out
}

/// The feeds `source` publishes in `region`: the stored list while it is
/// younger than [`STORE_CALL_MAX_AGE`] (twice that when `budget_left`, the
/// calls this fetch may still make, is one or none), otherwise the store's
/// `listFeeds` answer, stored for the next fetch. A failed call keeps the
/// stored list.
///
/// # Returns
///
/// The feeds, whether the store was called, and whether the list is known:
/// false when no stored list could be read (or the store never published
/// one) and no new one was published, or when a new answer could not be stored (the stored list is
/// returned then, the one ranking reads). An unknown list leaves the fetch
/// incomplete, so the saved candidates stay.
async fn store_feed_list(
    library: &LibraryStore,
    allowance: Option<CallAllowance<'_>>,
    source: &dyn ContentSource,
    key: &str,
    region: &str,
    budget_left: usize,
) -> (Vec<bookclerk_library::StoreFeed>, bool, bool) {
    let plugin_key = source.plugin_key();
    // The last answer's time, kept even when it named no feeds, so a store
    // without any is not asked again on every fetch. It is read before the
    // rows: a list published between the two reads is then newer than the
    // time, never older, so stale rows are never taken for a fresh list.
    let listed_at = library.store_feeds_listed_at(key, region).await;
    // A failed read is not an empty list: the store is asked again when
    // the allowance permits, and otherwise the list stays unknown.
    let stored = match library.store_feeds_of(key, region).await {
        Ok(stored) => Some(stored),
        Err(err) => {
            tracing::debug!(store = %source.id(), error = %err, "store feeds read failed");
            None
        }
    };
    let listed_at = match listed_at {
        Ok(at) => at,
        Err(err) => {
            tracing::debug!(store = %source.id(), error = %err, "store feed list read failed");
            stored
                .as_ref()
                .and_then(|s| s.first())
                .map(|feed| feed.listed_at)
        }
    };
    // The rows are read in keyset pages, so a list published during the
    // read can leave them a mix of two lists. Every row of one list
    // carries its time, and the time read again after the rows must not
    // have moved: otherwise the rows are no list at all, read as unread.
    let stored = match stored {
        Some(rows) => {
            let after = library
                .store_feeds_listed_at(key, region)
                .await
                .ok()
                .flatten();
            if feed_rows_are_one_list(listed_at, &rows, after) {
                Some(rows)
            } else {
                tracing::debug!(store = %source.id(), "store feeds changed while read");
                None
            }
        }
        None => None,
    };
    // The stored list is known only when the store published one: rows,
    // or the time of an answer that named no feeds. A store never listed
    // has no list to fall back on.
    let known = stored.is_some() && listed_at.is_some();
    let now = Utc::now();
    let stored_or_none = |stored: Option<Vec<_>>| stored.unwrap_or_default();
    // A fetch with room for one call at most keeps a list up to twice as
    // old, so it can spend that call on a feed page instead of naming the
    // feeds again on every fetch.
    let max_age = if budget_left <= 1 {
        STORE_CALL_MAX_AGE * 2
    } else {
        STORE_CALL_MAX_AGE
    };
    if known && listed_at.is_some_and(|at| at + max_age > now) {
        return (stored_or_none(stored), false, true);
    }
    // Naming the feeds is a store call like any other: reserved against
    // the durable allowance first.
    if let Some(allowance) = allowance {
        if !allowance
            .reserve(library, &call_key(key, "feed-list", &[region]))
            .await
        {
            return (stored_or_none(stored), false, known);
        }
    }
    let listed = match tokio::time::timeout(STORE_CALL_TIMEOUT, source.list_feeds()).await {
        Ok(Ok(listed)) => listed,
        Ok(Err(err)) => {
            tracing::debug!(store = %source.id(), error = %err, "listFeeds failed");
            return (stored_or_none(stored), true, known);
        }
        Err(_) => {
            tracing::debug!(store = %source.id(), "listFeeds timed out");
            return (stored_or_none(stored), true, known);
        }
    };
    let feeds: Vec<bookclerk_library::StoreFeed> = listed
        .into_iter()
        .filter(|d| {
            d.regions.is_empty() || d.regions.iter().any(|r| r.eq_ignore_ascii_case(region))
        })
        .map(|d| bookclerk_library::StoreFeed {
            store_key: key.to_string(),
            source: source.id().to_string(),
            plugin_key: plugin_key.to_string(),
            marketplace: region.to_string(),
            call_key: call_key(key, "feed", &[&d.feed_id, region]),
            title: d.title,
            subtitle: d.subtitle,
            kind: feed_kind_name(d.kind).to_string(),
            attribution_label: d.attribution.label,
            attribution_url: d.attribution.url,
            refresh_hours: d.refresh_every_hours.filter(|h| *h > 0),
            feed_id: d.feed_id,
            listed_at: now,
        })
        .collect();
    // The fetch plans from the list ranking reads: a new answer that could
    // not be stored gives way to the stored one, and the fetch stays
    // incomplete until the new list is published.
    if let Err(err) = library.replace_store_feeds(key, region, &feeds, now).await {
        tracing::debug!(store = %source.id(), error = %err, "store feeds write failed");
        return (stored_or_none(stored), true, false);
    }
    (feeds, true, true)
}

/// Whether `rows`, read in pages between two reads of the list time
/// (`before` and `after`), are all of one published list: the time did
/// not move and every row carries it. An empty read with an unchanged
/// time is the empty list that time names, or no list at all.
fn feed_rows_are_one_list(
    before: Option<DateTime<Utc>>,
    rows: &[bookclerk_library::StoreFeed],
    after: Option<DateTime<Utc>>,
) -> bool {
    before == after && rows.iter().all(|row| Some(row.listed_at) == before)
}

/// The longest refresh interval a feed may declare that the host honours:
/// 30 days.
const FEED_MAX_REFRESH_HOURS: u32 = 720;

/// How long a store feed's cached answer is kept: the longest refresh
/// interval honoured (30 days) plus the shelf grace (48 hours), so
/// pruning never drops an answer Discover may still reuse or show. The sum
/// is checked in a test.
pub const FEED_CALL_MAX_AGE: chrono::Duration = chrono::Duration::hours(768);

/// How long `feed`'s last answer stays fresh: the interval it declared
/// (capped at [`FEED_MAX_REFRESH_HOURS`]), never less than a day.
fn feed_refresh_age(feed: &bookclerk_library::StoreFeed) -> chrono::Duration {
    let hours = feed
        .refresh_hours
        .unwrap_or(24)
        .clamp(24, FEED_MAX_REFRESH_HOURS);
    chrono::Duration::hours(i64::from(hours))
}

/// How much longer than its refresh interval a feed's stored entries still
/// head its shelf, so two days the store could not answer keep the last
/// list on the page.
const FEED_SHELF_GRACE: chrono::Duration = chrono::Duration::hours(48);

/// How long `feed`'s stored entries still head its shelf: its refresh
/// interval ([`feed_refresh_age`]) plus [`FEED_SHELF_GRACE`].
fn feed_shelf_age(feed: &bookclerk_library::StoreFeed) -> chrono::Duration {
    feed_refresh_age(feed) + FEED_SHELF_GRACE
}

/// The stores' feeds in `region` as Discover shelves, each with the ranks
/// of the store editions among `stored` that it lists and of the works its
/// print and ebook entries were placed under (an audio edition of such an
/// entry, found by ISBN, takes its rank too). A feed whose
/// entries are older than [`feed_shelf_age`] has no shelf. A failed read
/// gives no feed shelves, which costs only those shelves.
async fn feed_shelves(
    library: &LibraryStore,
    region: &str,
    stored: &[bookclerk_library::StoredCandidate],
) -> Vec<crate::shelves::FeedShelf> {
    let feeds = match library.store_feeds(region).await {
        Ok(feeds) => feeds,
        Err(err) => {
            tracing::debug!(error = %err, "store feeds read failed");
            return Vec::new();
        }
    };
    if feeds.is_empty() {
        return Vec::new();
    }
    // One read per distinct shelf age (most feeds share the daily one).
    let mut by_age: BTreeMap<chrono::Duration, Vec<String>> = BTreeMap::new();
    for feed in &feeds {
        by_age
            .entry(feed_shelf_age(feed))
            .or_default()
            .push(feed.call_key.clone());
    }
    let mut calls = HashMap::new();
    for (age, keys) in by_age {
        match library.get_discover_store_calls(&keys, age).await {
            Ok(found) => calls.extend(found),
            Err(err) => {
                tracing::debug!(error = %err, "feed entries read failed");
                return Vec::new();
            }
        }
    }
    // The work recommendations recorded with the feeds' answers. A failed
    // read costs only their ranks.
    let call_keys: Vec<String> = feeds.iter().map(|f| f.call_key.clone()).collect();
    let feed_works = library
        .store_feed_works(&call_keys)
        .await
        .unwrap_or_else(|err| {
            tracing::debug!(error = %err, "feed works read failed");
            Vec::new()
        });
    let mut works_of: HashMap<&str, Vec<&bookclerk_library::PlacedFeedWork>> = HashMap::new();
    for work in &feed_works {
        works_of
            .entry(work.call_key.as_str())
            .or_default()
            .push(work);
    }
    // The store editions each ISBN names among the stored listings, so an
    // audio edition the lookup found for an entry takes the entry's rank
    // even where the resolver placed it under another work.
    let mut by_isbn: HashMap<String, Vec<(&str, &str)>> = HashMap::new();
    for row in stored {
        if let Some(isbn) = row
            .listing
            .isbn
            .as_deref()
            .and_then(crate::edition_lookups::isbn13)
        {
            by_isbn
                .entry(isbn)
                .or_default()
                .push((row.source.as_str(), row.listing.product_id.as_str()));
        }
    }
    // The store edition each stored listing is.
    let editions: HashMap<&str, (&str, &str)> = stored
        .iter()
        .map(|row| {
            (
                row.listing.id.as_str(),
                (row.source.as_str(), row.listing.product_id.as_str()),
            )
        })
        .collect();
    // Two instances of one storefront may publish the same feed id: they
    // share its shelf, each entry at its best rank.
    let mut shelves: Vec<crate::shelves::FeedShelf> = Vec::new();
    for shelf in feeds.into_iter().filter_map(|feed| {
        let hits = calls.get(&feed.call_key)?;
        let mut ranks = HashMap::new();
        for hit in hits {
            let (Some(rank), Some((source, product))) =
                (hit.rank_hint, editions.get(hit.listing_id.as_str()))
            else {
                continue;
            };
            ranks
                .entry(((*source).to_string(), (*product).to_string()))
                .and_modify(|have: &mut u32| *have = (*have).min(rank))
                .or_insert(rank);
        }
        let mut work_ranks: HashMap<String, u32> = HashMap::new();
        for work in works_of.get(feed.call_key.as_str()).into_iter().flatten() {
            let rank = work.entry.rank;
            if let Some(work_id) = &work.work_id {
                work_ranks
                    .entry(work_id.clone())
                    .and_modify(|have| *have = (*have).min(rank))
                    .or_insert(rank);
            }
            for edition in work
                .audio_isbns
                .iter()
                .filter_map(|i| by_isbn.get(i))
                .flatten()
            {
                ranks
                    .entry((edition.0.to_string(), edition.1.to_string()))
                    .and_modify(|have: &mut u32| *have = (*have).min(rank))
                    .or_insert(rank);
            }
        }
        Some(crate::shelves::FeedShelf {
            id: crate::shelves::FeedShelf::shelf_id(&feed.source, &feed.feed_id),
            title: feed.title,
            subtitle: Some(feed.attribution_label),
            ranks,
            work_ranks,
        })
    }) {
        if let Some(have) = shelves.iter_mut().find(|have| have.id == shelf.id) {
            for (edition, rank) in shelf.ranks {
                have.ranks
                    .entry(edition)
                    .and_modify(|r| *r = (*r).min(rank))
                    .or_insert(rank);
            }
            for (work, rank) in shelf.work_ranks {
                have.work_ranks
                    .entry(work)
                    .and_modify(|r| *r = (*r).min(rank))
                    .or_insert(rank);
            }
        } else {
            shelves.push(shelf);
        }
    }
    shelves
}

/// The stored spelling of a feed kind.
fn feed_kind_name(kind: bookclerk_plugin_abi::FeedKind) -> &'static str {
    match kind {
        bookclerk_plugin_abi::FeedKind::Unspecified => "unspecified",
        bookclerk_plugin_abi::FeedKind::Bestseller => "bestseller",
        bookclerk_plugin_abi::FeedKind::Deals => "deals",
        bookclerk_plugin_abi::FeedKind::Editorial => "editorial",
        bookclerk_plugin_abi::FeedKind::Award => "award",
    }
}

/// One feed read by [`read_feed_hits`].
#[derive(Debug)]
struct FeedRead {
    /// The audio entries of a store that sells, as catalog hits in rank
    /// order.
    hits: Vec<CatalogHit>,
    /// The other entries with an ISBN (print and ebook ones, and every
    /// entry of a catalog-only storefront), as work recommendations in
    /// rank order ([`feed_work`]).
    works: Vec<bookclerk_library::FeedWork>,
    /// True when the read reached the feed's last page, the entry cap or
    /// the page cap ([`FEED_MAX_PAGES`], the most of any list Discover
    /// reads); false when the caller's page budget, the allowance or the
    /// fetch deadline stopped it with pages left.
    finished: bool,
}

/// Reads up to [`FEED_MAX_ENTRIES`] entries of `feed`, page by page, as
/// catalog hits in rank order: each carries the feed as its origin and its
/// rank as `rank_hint`. Entries for print or ebook editions, and every
/// entry of a catalog-only storefront (one patrons connect no account to,
/// so nothing on it can be bought), do not become candidates: those with
/// an ISBN are returned as work recommendations instead ([`feed_work`]),
/// up to [`FEED_MAX_ENTRIES`] of them.
///
/// Each page is a store call: at most `max_pages` are read, `pages` counts
/// them, and every page after the first (which the caller reserved) is
/// reserved against the durable `allowance`, and every page is checked
/// against `deadline` before it is asked for.
///
/// # Returns
///
/// The hits, and whether the read reached the feed's end.
///
/// # Errors
///
/// Any page's error: a list read only in part is not an answer. Pages left
/// unread because the budget, the allowance or the deadline ran out are
/// not an error; the read ends with what it has, marked unfinished.
async fn read_feed_hits(
    library: &LibraryStore,
    allowance: Option<CallAllowance<'_>>,
    source: &dyn ContentSource,
    feed: &bookclerk_library::StoreFeed,
    max_pages: usize,
    deadline: std::time::Instant,
    pages: &std::sync::atomic::AtomicUsize,
) -> bookclerk_source::Result<FeedRead> {
    let mut hits = Vec::new();
    let mut works = Vec::new();
    // Position of the next entry in the feed's answer, over every page.
    let mut position = 0u32;
    let mut cursor = String::new();
    // A storefront that sells nothing (no sign-in, no open titles) only
    // publishes lists, so none of its entries is an
    // audiobook a patron can buy there: its audio entries are work
    // recommendations too, and the edition lookups find the audiobooks
    // other stores sell (an audiobook chart from a store Bookclerk cannot
    // buy from).
    let sells = source.sells_titles();
    for page in 0..max_pages.min(FEED_MAX_PAGES) {
        if page > 0 {
            if let Some(allowance) = allowance {
                let page_key = call_key(&feed.call_key, "feed-page", &[&page.to_string()]);
                if !allowance.reserve(library, &page_key).await {
                    return Ok(FeedRead {
                        hits,
                        works,
                        finished: false,
                    });
                }
            }
        }
        // Every page, the first included (its reservation may have waited
        // past the deadline), starts only while the fetch still has time.
        if std::time::Instant::now() >= deadline {
            return Ok(FeedRead {
                hits,
                works,
                finished: false,
            });
        }
        pages.store(page + 1, std::sync::atomic::Ordering::Relaxed);
        let query = bookclerk_source::FeedQuery {
            feed_id: feed.feed_id.clone(),
            region: feed.marketplace.clone(),
            cursor: std::mem::take(&mut cursor),
            limit: 0,
        };
        let read = match tokio::time::timeout(STORE_CALL_TIMEOUT, source.read_feed(&query)).await {
            Ok(Ok(Some(read))) => read,
            // The store no longer has the feed: nothing more to read.
            Ok(Ok(None)) => {
                return Ok(FeedRead {
                    hits,
                    works,
                    finished: true,
                })
            }
            // A later page that fails leaves the list partial: the whole
            // read fails, so a part of it is never stored as the feed.
            Ok(Err(err)) => return Err(err),
            // A page that takes too long fails the read like any page error.
            Err(_) => return Err(bookclerk_source::SourceError::api("feed page timed out")),
        };
        // Audio entries and work recommendations share the entry cap, so
        // a list of print books reaching it is read in full too.
        let full = |hits: &Vec<_>, works: &Vec<_>| hits.len() + works.len() >= FEED_MAX_ENTRIES;
        for entry in read.entries {
            if full(&hits, &works) {
                break;
            }
            let at = position;
            position = position.saturating_add(1);
            if !sells || entry.hit.media_kind != bookclerk_source::records::MediaKind::Audio {
                works.extend(feed_work(at, entry.rank, &entry.hit));
                continue;
            }
            let mut hit = entry.hit;
            hit.origin = feed_origin(&feed.title);
            hit.rank_hint = Some(entry.rank);
            hits.push(hit);
        }
        match read.next_cursor {
            Some(next) if !full(&hits, &works) => cursor = next,
            _ => {
                return Ok(FeedRead {
                    hits,
                    works,
                    finished: true,
                })
            }
        }
    }
    // Pages ran out with a cursor left: the caller's budget stopped the
    // read, unless it was the page cap every read stops at.
    Ok(FeedRead {
        hits,
        works,
        finished: max_pages >= FEED_MAX_PAGES,
    })
}

/// The work recommendation a feed entry is (a print or ebook one, or any
/// entry of a catalog-only storefront): its first
/// identifier that is an ISBN (as ISBN-13), title and authors. `None` when
/// it carries no ISBN, since nothing then places it under a work.
///
/// # Arguments
///
/// * `position` - The entry's position in the feed's answer, from 0.
/// * `rank` - Its rank on the list.
/// * `hit` - The entry as the store gave it.
fn feed_work(position: u32, rank: u32, hit: &CatalogHit) -> Option<bookclerk_library::FeedWork> {
    let isbn = hit
        .identifiers
        .iter()
        .filter(|id| id.scheme == bookclerk_source::records::IdentifierScheme::Isbn)
        .find_map(|id| crate::edition_lookups::isbn13(&id.value))?;
    let title = hit.title.trim();
    if title.is_empty() {
        return None;
    }
    let authors: Vec<&str> = hit
        .credits
        .iter()
        .filter(|c| c.role == bookclerk_source::records::CreditRole::Author)
        .map(|c| c.name.trim())
        .filter(|n| !n.is_empty())
        .collect();
    Some(bookclerk_library::FeedWork {
        position,
        rank,
        isbn,
        title: title.to_string(),
        authors: (!authors.is_empty()).then(|| authors.join(", ")),
    })
}

/// True when a candidate's origin names a series or person the subject
/// follows. A candidate found several ways joins its origins with `"; "`
/// ([`crate::identity`]), so any part may name the follow.
pub(crate) fn from_a_follow(origin: &str) -> bool {
    origin
        .split("; ")
        .any(|part| part.starts_with(FOLLOW_ORIGIN))
}

/// Gives `row` the seed another find of the same listing came from, when it
/// has none: a title one of the person's own books or wishes also led to is
/// not there for a browsed genre alone.
///
/// # Arguments
///
/// * `row` - The listing's row.
/// * `seed_title` - Title of the other find's seed, if it had one.
/// * `seed_categories` - That seed's genres.
fn join_seed(row: &mut CandidateRef, seed_title: Option<String>, seed_categories: Option<String>) {
    if row.seed_title.is_none() && seed_title.is_some() {
        row.seed_title = seed_title;
        row.seed_categories = seed_categories;
    }
}

/// Adds the follow parts of `other` to `origin`, for one listing found
/// both by a call and by a follow; the ranking reads any part
/// ([`from_a_follow`]).
fn join_follow_origin(origin: &mut String, other: &str) {
    for part in other.split("; ").filter(|p| p.starts_with(FOLLOW_ORIGIN)) {
        if !origin.split("; ").any(|have| have == part) {
            if !origin.is_empty() {
                origin.push_str("; ");
            }
            origin.push_str(part);
        }
    }
}

/// `origin` without the parts that name a follow; `None` when nothing
/// else is left. A fetch reads the follows afresh, so a stored follow part
/// may name one the subject no longer has.
fn without_follow_origin(origin: &str) -> Option<String> {
    if !from_a_follow(origin) {
        return Some(origin.to_string());
    }
    let rest: Vec<&str> = origin
        .split("; ")
        .filter(|part| !part.is_empty() && !part.starts_with(FOLLOW_ORIGIN))
        .collect();
    (!rest.is_empty()).then(|| rest.join("; "))
}

/// Adds the parts of `other` that do not name a follow to `origin`, for a
/// kept row whose listing a follow found again: the follow part is fresh,
/// the rest (a deal, a seed) is kept.
fn join_other_origin(origin: &mut String, other: &str) {
    for part in other
        .split("; ")
        .filter(|p| !p.is_empty() && !p.starts_with(FOLLOW_ORIGIN))
    {
        if !origin.split("; ").any(|have| have == part) {
            if !origin.is_empty() {
                origin.push_str("; ");
            }
            origin.push_str(part);
        }
    }
}

/// Rewrites the follow parts of a store's stored rows from the follows
/// read afresh, for a store this fetch does not ask (its share of calls is
/// zero): a part naming a removed follow goes (and a row left with no
/// origin with it), a row whose listing a follow still names keeps that
/// follow's part, and a listing of `followed` not stored yet is added, as
/// those come from the pool at no store call. Nothing is written when no
/// row changes.
///
/// # Arguments
///
/// * `followed` - The followed listings this store lists in the region.
///
/// # Errors
///
/// Returns the library error.
async fn refresh_follow_origins(
    library: &LibraryStore,
    subject: &DiscoverSubject,
    store: CandidateStore<'_>,
    scope: SeedScope,
    followed: &[&FollowedListing],
) -> Result<()> {
    let stored: Vec<_> = library
        .list_discover_candidates(subject)
        .await?
        .into_iter()
        .filter(|c| c.store_key == store.key)
        .collect();
    let have: HashSet<&str> = stored.iter().map(|c| c.listing.id.as_str()).collect();
    let added: Vec<CandidateRef> = followed
        .iter()
        .filter(|f| !have.contains(f.listing.id.as_str()))
        .map(|f| CandidateRef {
            listing_id: f.listing.id.clone(),
            origin: f.origin.clone(),
            seed_title: None,
            seed_categories: None,
            starter_genre: None,
        })
        .collect();
    let followed_origin: HashMap<&str, &str> = followed
        .iter()
        .map(|f| (f.listing.id.as_str(), f.origin.as_str()))
        .collect();
    // A stored row changes when it names a follow (the part is rewritten)
    // or a follow now names its listing (the part is added).
    let changes = stored
        .iter()
        .any(|c| from_a_follow(&c.origin) || followed_origin.contains_key(c.listing.id.as_str()));
    if added.is_empty() && !changes {
        return Ok(());
    }
    let mut rows: Vec<CandidateRef> = stored
        .into_iter()
        .filter_map(|c| {
            let mut origin = without_follow_origin(&c.origin).unwrap_or_default();
            if let Some(fresh) = followed_origin.get(c.listing.id.as_str()) {
                join_follow_origin(&mut origin, fresh);
            }
            (!origin.is_empty()).then_some(CandidateRef {
                listing_id: c.listing.id,
                origin,
                seed_title: c.seed_title,
                seed_categories: c.seed_categories,
                starter_genre: c.starter_genre,
            })
        })
        .collect();
    rows.extend(added);
    library
        .replace_discover_candidates(subject, store, scope, &rows)
        .await?;
    Ok(())
}

/// The followed listings a store lists in `region` (a listing with no
/// marketplace is listed in every region).
fn store_followed<'a>(
    followed: &'a [FollowedListing],
    plugin_key: &str,
    region: &str,
) -> Vec<&'a FollowedListing> {
    followed
        .iter()
        .filter(|f| f.listing.plugin_key.eq_ignore_ascii_case(plugin_key))
        .filter(|f| {
            f.listing.marketplace.is_empty() || f.listing.marketplace.eq_ignore_ascii_case(region)
        })
        .collect()
}

/// Origin of a candidate a follow brings, before the followed name; the
/// ranking files such candidates on the "From what you follow" shelf.
pub(crate) const FOLLOW_ORIGIN: &str = "you follow";

/// Most works of followed series and people one fetch brings in.
const MAX_FOLLOWED_WORKS: usize = 80;

/// [`FOLLOW_ORIGIN`] of a work a followed person only reads, whose name
/// comes after it. The listing found may be another recording of the work,
/// so its own narrators do not tell.
const NARRATOR_FOLLOW_ORIGIN: &str = "you follow (narrator)";

/// The origin part of a follow named `name`: `only_read` when it is of a
/// person who reads the work and did not write it.
fn follow_origin(only_read: bool, name: &str) -> String {
    let start = if only_read {
        NARRATOR_FOLLOW_ORIGIN
    } else {
        FOLLOW_ORIGIN
    };
    format!("{start} {name}")
}

/// `origin` without the parts whose followed name `scope` hides; `None`
/// when nothing else is left. A stored origin does not say whether a
/// follow is of a series or of a person, so a name hidden as either goes.
///
/// # Arguments
///
/// * `origin` - A stored candidate's origin.
/// * `scope` - What the subject may see.
fn without_hidden_follows(origin: &str, scope: &bookclerk_library::WorkScope) -> Option<String> {
    let names_hidden = |part: &str| {
        let person = part.strip_prefix(NARRATOR_FOLLOW_ORIGIN);
        person
            .or_else(|| part.strip_prefix(FOLLOW_ORIGIN))
            .is_some_and(|name| {
                let name = name.trim();
                scope.hides_person(name) || (person.is_none() && scope.hides_series(name))
            })
    };
    if !origin.split("; ").any(names_hidden) {
        return Some(origin.to_string());
    }
    let rest: Vec<&str> = origin
        .split("; ")
        .filter(|part| !part.is_empty() && !names_hidden(part))
        .collect();
    (!rest.is_empty()).then(|| rest.join("; "))
}

/// Whether a follow of a series or of who wrote it brought the candidate,
/// and not only one of who reads it: a followed narrator reads children's books for
/// readers who do not.
pub(crate) fn follows_writer_or_series(origin: &str) -> bool {
    origin
        .split("; ")
        .any(|part| part.starts_with(FOLLOW_ORIGIN) && !part.starts_with(NARRATOR_FOLLOW_ORIGIN))
}

/// A pool listing of a work by a series or person the subject follows.
#[derive(Debug, Clone)]
pub(crate) struct FollowedListing {
    /// The candidate's origin: a [`follow_origin`] part for each follow that
    /// names its work.
    origin: String,
    /// The listing.
    listing: bookclerk_library::CatalogListingRecord,
}

/// The pool listings of the works the subject's follows name that the
/// library does not hold, at most [`MAX_FOLLOWED_WORKS`] works. A follow
/// whose name the subject's scope hides brings none, as a card would name
/// it. Best effort: a failed read brings none (`None`), and the fetch goes on.
async fn followed_listings(
    library: &LibraryStore,
    subject: &DiscoverSubject,
) -> Option<Vec<FollowedListing>> {
    let read = async {
        let mut origin_of: HashMap<String, String> = HashMap::new();
        let mut order: Vec<String> = Vec::new();
        let scope = bookclerk_control_plane::work_scope_for_subject(library, subject).await?;
        for follow in library.list_follows(subject).await? {
            if scope
                .as_ref()
                .is_some_and(|scope| scope.hides_followed(follow.kind, &follow.name))
            {
                continue;
            }
            let Some(followed) = library.followed_works(follow.kind, &follow.id).await? else {
                continue;
            };
            for work in followed.work_ids {
                let part = follow_origin(followed.only_read.contains(&work), &follow.name);
                let known = origin_of.entry(work.clone()).or_insert_with(|| {
                    order.push(work);
                    String::new()
                });
                join_follow_origin(known, &part);
            }
        }
        let held = library.held_works(&order).await?;
        let works: Vec<String> = order
            .into_iter()
            .filter(|w| !held.contains(w))
            .take(MAX_FOLLOWED_WORKS)
            .collect();
        let by_work = library.pool_listings_of_works(&works).await?;
        let ids: Vec<String> = by_work.values().flatten().cloned().collect();
        let work_of: HashMap<String, String> = by_work
            .iter()
            .flat_map(|(work, ids)| ids.iter().map(move |id| (id.clone(), work.clone())))
            .collect();
        let listings = library.catalog_listings(&ids).await?;
        anyhow::Ok(
            listings
                .into_iter()
                .filter_map(|listing| {
                    let origin = origin_of.get(work_of.get(&listing.id)?)?.clone();
                    Some(FollowedListing { origin, listing })
                })
                .collect(),
        )
    };
    match read.await {
        Ok(listings) => Some(listings),
        Err(err) => {
            tracing::warn!(subject = %subject.key(), error = %err, "discover: follows could not be read");
            None
        }
    }
}

/// Whether a title is a book of its own, not a compilation of books sold
/// one by one, which the shelves leave out.
///
/// # Arguments
///
/// * `store` - Source id of the store that lists it.
/// * `title` - The title as the store prints it.
/// * `subtitle` - The subtitle, when the store gives one.
/// * `exclude_series_sets` - Whether GraphicAudio's series sets count as
///   compilations.
fn sold_alone(store: &str, title: &str, subtitle: Option<&str>, exclude_series_sets: bool) -> bool {
    !crate::candidates::is_compilation(title, subtitle)
        && !(exclude_series_sets
            && store.eq_ignore_ascii_case("graphicaudio")
            && crate::candidates::looks_like_series_set(title))
}

/// Origin of a candidate the pool alone brings for a browsed genre, before
/// the genre's name.
const POOL_GENRE_ORIGIN: &str = "also listed in";

/// Most titles the pool adds to one genre of one store in a fetch, twice
/// what the store itself is asked for: the ranking drops those that do not
/// fit the taste, so a shelf needs several times what it shows.
const POOL_GENRE_TITLES: usize = 48;

/// Most pooled listings read for one genre of one store. Titles the
/// library holds, the store named itself, or the reader's languages leave
/// out do not count towards [`POOL_GENRE_TITLES`].
const POOL_GENRE_READ: u64 = 256;

/// Whether a candidate's origin says the pool alone brought it, for a
/// browsed genre: nothing the store answered for this person names it.
pub(crate) fn only_pool_listed(origin: &str) -> bool {
    origin
        .split("; ")
        .all(|part| part.starts_with(POOL_GENRE_ORIGIN))
}

/// What a fetch keeps of the origin of a candidate stored by an earlier
/// one: the part the pool brought stays until the pool is read again, and
/// any other until the store answers in full. `None` when nothing stays.
///
/// # Arguments
///
/// * `origin` - The stored candidate's origin.
/// * `answered` - Whether the store answered this fetch in full.
/// * `pool_read` - Whether the pool's genre listings were read.
fn kept_origin(origin: &str, answered: bool, pool_read: bool) -> Option<String> {
    let kept: Vec<&str> = origin
        .split("; ")
        .filter(|part| {
            if part.starts_with(POOL_GENRE_ORIGIN) {
                !pool_read
            } else {
                !answered
            }
        })
        .collect();
    (!kept.is_empty()).then(|| kept.join("; "))
}

/// What the pool is asked for one store's genre shelves.
struct GenreFill<'a> {
    /// The store's source id.
    store: &'a str,
    /// The store's plugin key.
    plugin_key: &'a str,
    /// The marketplace browsed.
    region: &'a str,
    /// The genres the taste leans to ([`taste_genres`]).
    genres: &'a [String],
    /// The languages the shelves show.
    languages: &'a crate::recommend::ShelfLanguages,
    /// Whether GraphicAudio's series sets are left out.
    exclude_series_sets: bool,
}

/// The pool's listings of each genre the taste leans to, at one store, at
/// no store call: a store answers a genre with its few most popular titles,
/// while the pool holds every listing any earlier answer named.
///
/// Best effort: a failed read brings none (`None`), and the fetch goes on.
///
/// # Arguments
///
/// * `owned` - The titles the library holds, which are left out.
///
/// # Returns
///
/// The rows of each genre, most rated first, in the genres' order.
async fn pooled_genre_rows(
    library: &LibraryStore,
    fill: &GenreFill<'_>,
    owned: &OwnedIdentities,
) -> Option<Vec<Vec<CandidateRef>>> {
    let mut out = Vec::with_capacity(fill.genres.len());
    for genre in fill.genres {
        let listed = library
            .pooled_genre_listings(fill.plugin_key, fill.region, genre, POOL_GENRE_READ)
            .await;
        let listed = match listed {
            Ok(listed) => listed,
            Err(err) => {
                tracing::warn!(store = fill.store, error = %err, "discover: the pool's genre listings could not be read");
                return None;
            }
        };
        // A held work may be listed here under a product id of its own.
        let works: Vec<String> = listed.iter().filter_map(|l| l.work_id.clone()).collect();
        let held = match library.held_works(&works).await {
            Ok(held) => held,
            Err(err) => {
                tracing::warn!(store = fill.store, error = %err, "discover: the works the library holds could not be read");
                return None;
            }
        };
        let rows = listed
            .into_iter()
            .filter(|l| l.work_id.as_ref().is_none_or(|work| !held.contains(work)))
            .filter(|l| {
                sold_alone(
                    fill.store,
                    &l.title,
                    l.subtitle.as_deref(),
                    fill.exclude_series_sets,
                )
            })
            .filter(|l| {
                l.language
                    .as_deref()
                    .and_then(bookclerk_source::normalize_language)
                    .is_none_or(|code| fill.languages.allows(&code))
            })
            .filter(|l| {
                !owned.asins.contains(&l.product_id.to_ascii_uppercase())
                    && !owned.isbns.contains(&l.product_id)
                    && !owned
                        .products
                        .contains(&format!("{}:{}", fill.store, l.product_id))
            })
            .map(|l| CandidateRef {
                listing_id: l.id,
                origin: format!("{POOL_GENRE_ORIGIN} {genre}"),
                seed_title: None,
                seed_categories: None,
                starter_genre: Some(genre.clone()),
            })
            .collect();
        out.push(rows);
    }
    Some(out)
}

/// Adds up to [`POOL_GENRE_TITLES`] of each genre's pooled rows to a
/// store's rows, leaving out listings the store's rows already name: those
/// keep the reason the store gave.
///
/// # Arguments
///
/// * `rows` - The store's rows.
/// * `filled` - Each genre's rows, from [`pooled_genre_rows`].
fn add_genre_rows(rows: &mut Vec<CandidateRef>, filled: Vec<Vec<CandidateRef>>) {
    let mut named: HashSet<String> = rows.iter().map(|row| row.listing_id.clone()).collect();
    for genre in filled {
        let fresh = genre
            .into_iter()
            .filter(|row| named.insert(row.listing_id.clone()))
            .take(POOL_GENRE_TITLES);
        rows.extend(fresh);
    }
}

/// What one store's fetch produced.
struct StoreFetch {
    /// The candidates with their pool listings, in the order asked.
    candidates: Vec<PooledCandidate>,
    /// Whether any call returned a title. An empty answer counts as no
    /// answer: plugin adapters report some guest failures as an empty
    /// success, and those must not erase the store's shelves, so a fetch
    /// with no answer keeps the stored rows.
    answered: bool,
    /// Whether every answer was available in full. An incomplete fetch
    /// keeps the store's previously saved candidates beside the new ones.
    complete: bool,
}

/// One storefront answer read from the pool.
struct StoreAnswer {
    /// The answer's candidates, in its order.
    candidates: Vec<PooledCandidate>,
    /// Whether the pool supplied a full answer to this request.
    complete: bool,
}

/// One store’s fixed share of a durable fetch.
#[derive(Debug, Clone, Copy)]
struct CallAllowance<'a> {
    /// Id of the original, unpinned subject job.
    fetch_id: &'a str,
    /// Durable instance identity, or plugin key for a local standalone source.
    store_id: &'a str,
    /// Total slots for this store across all attempts.
    calls: usize,
}

impl CallAllowance<'_> {
    /// Reserves before the request so an ambiguous failure cannot overspend.
    async fn reserve(self, library: &LibraryStore, key: &str) -> bool {
        library.reserve_discover_call(self.fetch_id, self.store_id, key, self.calls).await
            .unwrap_or_else(|err| {
                tracing::warn!(error = %err, store = self.store_id, "could not reserve storefront call");
                false
            })
    }
}

/// The store a fetch is asking, as the pool needs it.
struct StoreRef<'a> {
    /// Durable limit for requests missing from the answer cache.
    allowance: Option<CallAllowance<'a>>,
    /// Storefront plugin id (`audible`), the candidates' `source`.
    id: &'a str,
    /// Its PluginKey, the listings' `plugin_key`.
    plugin_key: &'a str,
    /// Marketplace the store is asked about.
    region: &'a str,
}

/// Returns a cached answer, or makes the call (within `timeout`: one
/// [`STORE_CALL_TIMEOUT`] for a single call; a paged feed read times each
/// page itself), resolves its titles into the listing pool and caches the
/// listings.
///
/// Either way the candidates are read back from the pool, so a cached and
/// a fresh answer give the same fields, and a price another subject's
/// fetch stored already shows.
///
/// # Returns
///
/// The answer, and whether the store was asked (`false` for a cached
/// answer). The answer is `None` when the call failed or timed out; the
/// failure is logged, not cached. An empty answer is returned but not cached either, since it may
/// be a guest failure the adapter softened, so the next subject asks again.
/// An answer with titles that could not be placed in the pool is returned
/// without them, marked incomplete, and not cached; an answer whose cache
/// write failed is marked incomplete too. When the durable
/// allowance prevents repeating an uncached call, the answer is incomplete.
async fn cached_or_call<F, Fut>(
    library: &LibraryStore,
    store: &StoreRef<'_>,
    cache: &mut AnswerCache,
    key: &str,
    timeout: Duration,
    call: F,
) -> (Option<StoreAnswer>, bool)
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = bookclerk_source::Result<Vec<CatalogHit>>>,
{
    let slot = CallSlot {
        key,
        kind: StoreCallKind::Daily,
    };
    cached_or_call_as(library, store, cache, slot, timeout, call).await
}

/// Where a store call's answer is cached.
#[derive(Debug, Clone, Copy)]
struct CallSlot<'a> {
    /// The call's key ([`call_key`]).
    key: &'a str,
    /// How long the answer is kept.
    kind: StoreCallKind,
}

/// [`cached_or_call`] for an answer kept as `slot` says.
///
/// # Returns
///
/// As [`cached_or_call`].
async fn cached_or_call_as<F, Fut>(
    library: &LibraryStore,
    store: &StoreRef<'_>,
    cache: &mut AnswerCache,
    slot: CallSlot<'_>,
    timeout: Duration,
    call: F,
) -> (Option<StoreAnswer>, bool)
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = bookclerk_source::Result<Vec<CatalogHit>>>,
{
    let key = slot.key;
    // A listing the answer named is gone when this is `None`; ask the
    // store again.
    if let Some(found) = cache.answer(store.id, key) {
        let answer = StoreAnswer {
            candidates: found,
            complete: true,
        };
        return (Some(answer), false);
    }
    if let Some(allowance) = store.allowance {
        if !allowance.reserve(library, key).await {
            return (
                Some(StoreAnswer {
                    candidates: Vec::new(),
                    complete: false,
                }),
                false,
            );
        }
    }
    (
        call_and_pool(library, store, cache, slot, timeout, call).await,
        true,
    )
}

/// The store-call half of [`cached_or_call`]: makes the call, resolves its
/// titles into the pool and caches the listings.
///
/// # Returns
///
/// As [`cached_or_call`]'s answer.
async fn call_and_pool<F, Fut>(
    library: &LibraryStore,
    store: &StoreRef<'_>,
    cache: &mut AnswerCache,
    slot: CallSlot<'_>,
    timeout: Duration,
    call: F,
) -> Option<StoreAnswer>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = bookclerk_source::Result<Vec<CatalogHit>>>,
{
    let id = store.id;
    let CallSlot { key, kind } = slot;
    let hits = match tokio::time::timeout(timeout, call()).await {
        Ok(Ok(hits)) => hits,
        Ok(Err(err)) => {
            tracing::debug!(store = %id, error = %err, "discover store call failed");
            return None;
        }
        Err(_) => {
            tracing::debug!(store = %id, "discover store call timed out");
            return None;
        }
    };
    if hits.is_empty() {
        return Some(StoreAnswer {
            candidates: Vec::new(),
            complete: true,
        });
    }
    let now = Utc::now();
    let listings: Vec<_> = hits
        .iter()
        .map(|hit| catalog_listing(store.plugin_key, store.region, hit, now))
        .collect();
    let recorded = match library.record_catalog_listings(&listings).await {
        Ok(recorded) => recorded,
        Err(err) => {
            tracing::warn!(store = %id, error = %err, "discover could not store a store answer");
            return None;
        }
    };
    let call_hits: Vec<StoreCallHit> = hits
        .iter()
        .zip(recorded.ids)
        .filter_map(|(hit, listing_id)| {
            Some(StoreCallHit {
                listing_id: listing_id?,
                origin: hit.origin.clone(),
                rank_hint: hit.rank_hint,
            })
        })
        .collect();
    // An answer none of whose titles could be stored is not cached, like an
    // empty one, and neither is one with titles the resolver could not place
    // this time, so the store is asked again next time.
    let cacheable = !call_hits.is_empty() && recorded.unresolved == 0;
    // An answer that could not be cached is incomplete, so the saved
    // candidates stay: the cache still holds the answer before it, which
    // is what the shelves read.
    let mut written = true;
    if cacheable {
        if let Err(err) = library
            .put_discover_store_call(key, id, kind, &call_hits)
            .await
        {
            tracing::debug!(store = %id, error = %err, "discover store cache write failed");
            written = false;
        }
    }
    match cache.pool(library, &call_hits, Reread::All).await {
        Ok(()) => {
            let found = candidates_from(id, &call_hits, &cache.listings);
            // Later calls of this fetch with the same key reuse the answer,
            // as they would read it back from the cache.
            if cacheable {
                cache.calls.insert(key.to_string(), call_hits);
            }
            Some(StoreAnswer {
                candidates: found.unwrap_or_default(),
                complete: recorded.unresolved == 0 && written,
            })
        }
        Err(err) => {
            tracing::warn!(store = %id, error = %err, "discover pool read failed");
            None
        }
    }
}

/// Which listings [`AnswerCache::pool`] reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reread {
    /// Only listings not read yet.
    Missing,
    /// Every listing named, replacing what was read before.
    All,
}

/// The cached answers of one store's fetch and the pool listings they
/// name, read together before the calls are made.
#[derive(Default)]
struct AnswerCache {
    /// Fresh cached answers by call key, plus answers made during this
    /// fetch that were cached.
    calls: HashMap<String, Vec<StoreCallHit>>,
    /// Pool listings by id, for every answer in [`Self::calls`] and every
    /// fresh answer read so far.
    listings: HashMap<String, bookclerk_library::CatalogListingRecord>,
}

impl AnswerCache {
    /// Reads the cached answers of `keys` and the listings they name, in a
    /// few chunked reads. A failed read leaves the cache empty, so each
    /// call goes to the store, as a failed single read did.
    async fn read(library: &LibraryStore, store: &str, keys: &[String]) -> Self {
        let mut cache = Self::default();
        match library
            .get_discover_store_calls(keys, STORE_CALL_MAX_AGE)
            .await
        {
            Ok(calls) => cache.calls = calls,
            Err(err) => {
                tracing::debug!(store = %store, error = %err, "discover store cache read failed");
                return cache;
            }
        }
        let hits: Vec<StoreCallHit> = cache.calls.values().flatten().cloned().collect();
        if let Err(err) = cache.pool(library, &hits, Reread::Missing).await {
            tracing::debug!(store = %store, error = %err, "discover pool read failed");
            return Self::default();
        }
        cache
    }

    /// Forgets those of `keys` whose cached answer is empty and older than
    /// `max_age`, so the store is asked about them again. The cache itself
    /// keeps them until it answers. A failed read forgets none.
    ///
    /// # Returns
    ///
    /// The keys forgotten.
    async fn drop_empty(
        &mut self,
        library: &LibraryStore,
        keys: &HashSet<String>,
        max_age: chrono::Duration,
    ) -> HashSet<String> {
        let empty: Vec<String> = keys
            .iter()
            .filter(|key| self.calls.get(*key).is_some_and(Vec::is_empty))
            .cloned()
            .collect();
        if empty.is_empty() {
            return HashSet::new();
        }
        let recent = match library.get_discover_store_calls(&empty, max_age).await {
            Ok(recent) => recent,
            Err(err) => {
                tracing::debug!(error = %err, "older store answers could not be read");
                return HashSet::new();
            }
        };
        let old: HashSet<String> = empty
            .into_iter()
            .filter(|key| !recent.contains_key(key))
            .collect();
        self.calls.retain(|key, _| !old.contains(key));
        old
    }

    /// Adds the cached answers of `keys` that are younger than `max_age`
    /// (longer than the usual [`STORE_CALL_MAX_AGE`]), with the listings
    /// they name. A failed read adds nothing, so the calls go to the store.
    async fn adopt(&mut self, library: &LibraryStore, keys: &[String], max_age: chrono::Duration) {
        if keys.is_empty() {
            return;
        }
        let found = match library.get_discover_store_calls(keys, max_age).await {
            Ok(found) => found,
            Err(err) => {
                tracing::debug!(error = %err, "older store answers could not be read");
                return;
            }
        };
        let hits: Vec<StoreCallHit> = found.values().flatten().cloned().collect();
        if self.pool(library, &hits, Reread::Missing).await.is_ok() {
            self.calls.extend(found);
        }
    }

    /// Reads the pool listings of `hits`: those not read yet, or all of
    /// them after a call just recorded them, so later answers naming one
    /// show it as the call left it.
    ///
    /// # Errors
    ///
    /// Returns the library read error.
    async fn pool(
        &mut self,
        library: &LibraryStore,
        hits: &[StoreCallHit],
        reread: Reread,
    ) -> bookclerk_library::Result<()> {
        let missing: Vec<String> = hits
            .iter()
            .filter(|h| reread == Reread::All || !self.listings.contains_key(&h.listing_id))
            .map(|h| h.listing_id.clone())
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        if missing.is_empty() {
            return Ok(());
        }
        for listing in library.catalog_listings(&missing).await? {
            self.listings.insert(listing.id.clone(), listing);
        }
        Ok(())
    }

    /// The candidates of `key`'s cached answer, or `None` when there is
    /// none or a listing it names is no longer in the pool.
    fn answer(&self, source: &str, key: &str) -> Option<Vec<PooledCandidate>> {
        candidates_from(source, self.calls.get(key)?, &self.listings)
    }

    /// Whether the answer to `key` can be read without asking the store:
    /// it is cached and every listing it names is still in the pool.
    fn holds(&self, key: &str) -> bool {
        self.calls.get(key).is_some_and(|hits| {
            hits.iter()
                .all(|hit| self.listings.contains_key(&hit.listing_id))
        })
    }
}

/// Most series siblings one seed's pool answer adds after its related
/// titles.
const SERIES_EDGES: usize = 12;

/// Answers, in `cache`, each seed this store lists whose related list the
/// catalog fill read within [`crate::RELATED_MAX_AGE`]: the store's related
/// titles in its order, then the other books of the seed's series at the
/// store ([`LibraryStore::series_sibling_listings`]). Such a seed is then
/// read like a cached answer and costs no store call; a seed with no fresh
/// related list, or one the cache already answers, is left alone. A failed
/// read leaves every seed to the store.
///
/// A book of this store is found by its product id; a wish by its work
/// ([`wished_listings`]), never by its ISBN, which is not every store's
/// product id. A wish whose work the store does not list in the pool is
/// asked about by its title as before.
async fn pool_edges(
    library: &LibraryStore,
    source: &dyn ContentSource,
    region: &str,
    seeds: &[SeedTitle],
    seed_key: &(dyn Fn(&bookclerk_source::ExpandSeed) -> String + Sync),
    cache: &mut AnswerCache,
) {
    if !source.answers_related_listing() {
        return;
    }
    let own = |seed: &SeedTitle| {
        let s = seed.seed.source.as_str();
        seed.wished.is_none()
            && !seed.seed.product_id.trim().is_empty()
            && (s.eq_ignore_ascii_case(source.id()) || s.eq_ignore_ascii_case(source.plugin_key()))
    };
    let wanted: Vec<(&SeedTitle, String)> = seeds
        .iter()
        .filter(|seed| seed.wished.is_some() || own(seed))
        .map(|seed| (seed, seed_key(&seed.seed)))
        .filter(|(_, key)| !cache.holds(key))
        .collect();
    if wanted.is_empty() {
        return;
    }
    let products: Vec<bookclerk_library::ListedProduct> = wanted
        .iter()
        .map(|(seed, _)| {
            bookclerk_library::ListedProduct::new(
                source.plugin_key(),
                region,
                &seed.seed.product_id,
            )
        })
        .collect();
    let read = async {
        // Only a listing in the seed's own marketplace (or one that names
        // none) answers it: another market's list holds other products and
        // prices.
        let pooled: HashMap<_, _> = library
            .pooled_products(&products)
            .await?
            .into_iter()
            .filter(|(_, listing)| {
                listing.marketplace.is_empty() || listing.marketplace.eq_ignore_ascii_case(region)
            })
            .collect();
        let wished = wished_listings(library, source, region, &wanted).await?;
        // Each seed's own listings at this store, the one to prefer first.
        let listed: Vec<Vec<String>> = wanted
            .iter()
            .zip(&products)
            .map(|((seed, _), product)| match &seed.wished {
                Some(wish) => wished.get(&wish_key(wish)).cloned().unwrap_or_default(),
                None => pooled
                    .get(product)
                    .map(|l| l.id.clone())
                    .into_iter()
                    .collect(),
            })
            .collect();
        let seed_listings: Vec<String> = listed
            .iter()
            .flatten()
            .cloned()
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        let related = library
            .listing_relations_from(
                &seed_listings,
                bookclerk_library::RelationKind::Related,
                Utc::now() - crate::RELATED_MAX_AGE,
            )
            .await?;
        let fresh: Vec<String> = related.keys().cloned().collect();
        let siblings = library
            .series_sibling_listings(&fresh, source.plugin_key(), SERIES_EDGES)
            .await?;
        let named: Vec<String> = related
            .values()
            .chain(siblings.values())
            .flatten()
            .filter(|id| !cache.listings.contains_key(*id))
            .cloned()
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        let listings = library.catalog_listings(&named).await?;
        Ok::<_, bookclerk_library::LibraryError>((listed, related, siblings, listings))
    };
    let (listed, related, siblings, listings) = match read.await {
        Ok(read) => read,
        Err(err) => {
            tracing::debug!(store = %source.id(), error = %err, "discover pool edges read failed");
            return;
        }
    };
    for listing in listings {
        cache.listings.insert(listing.id.clone(), listing);
    }
    let id = source.id();
    for ((seed, key), listed) in wanted.into_iter().zip(listed) {
        let Some((from, related)) = listed
            .iter()
            .find_map(|id| related.get(id).map(|to| (id.as_str(), to)))
        else {
            continue;
        };
        let title = seed.seed.title.trim();
        let mut seen: HashSet<&str> = HashSet::new();
        let mut hits = Vec::new();
        for listing_id in related {
            if seen.insert(listing_id) {
                hits.push(StoreCallHit {
                    listing_id: listing_id.clone(),
                    origin: format!("{id} related to “{title}”"),
                    rank_hint: u32::try_from(hits.len() + 1).ok(),
                });
            }
        }
        let series = seed.seed.series.as_deref().map_or("", str::trim);
        for listing_id in siblings.get(from).into_iter().flatten() {
            if seen.insert(listing_id) {
                hits.push(StoreCallHit {
                    listing_id: listing_id.clone(),
                    origin: if series.is_empty() {
                        format!("{id} series of “{title}”")
                    } else {
                        format!("{id} series (“{series}”)")
                    },
                    rank_hint: None,
                });
            }
        }
        // An answer naming a listing the pool no longer has would read as
        // no answer; only listings read here are kept.
        hits.retain(|hit| cache.listings.contains_key(&hit.listing_id));
        if !hits.is_empty() {
            cache.calls.insert(key, hits);
        }
    }
}

/// What tells two wishes apart when their listings are looked up: the
/// work, the recording's track key and the edition.
type WishKey = (String, Option<String>, Option<String>);

/// The [`WishKey`] of `wish`.
fn wish_key(wish: &crate::candidates::WishedWork) -> WishKey {
    (
        wish.work_id.clone(),
        wish.recording
            .as_ref()
            .map(bookclerk_library::RecordingTrack::key),
        wish.edition_id.clone(),
    )
}

/// The pool listings of this store that sell what each wish among `wanted`
/// is for: its work, in a recording the wish accepts, in the store's
/// marketplace `region` (or one that names none).
///
/// # Returns
///
/// Listing ids by wish: the edition wished for first, then those that name
/// the marketplace, then by id. A wish the store does not list is left out.
///
/// # Errors
///
/// Returns the library read error.
async fn wished_listings(
    library: &LibraryStore,
    source: &dyn ContentSource,
    region: &str,
    wanted: &[(&SeedTitle, String)],
) -> std::result::Result<HashMap<WishKey, Vec<String>>, bookclerk_library::LibraryError> {
    let wishes: Vec<_> = wanted
        .iter()
        .filter_map(|(seed, _)| seed.wished.as_ref())
        .collect();
    if wishes.is_empty() {
        return Ok(HashMap::new());
    }
    let works: Vec<String> = wishes.iter().map(|wish| wish.work_id.clone()).collect();
    let recordings = library.work_recordings(&works).await?;
    let accepted = |wish: &crate::candidates::WishedWork| -> Vec<String> {
        recordings
            .get(&wish.work_id)
            .into_iter()
            .flatten()
            .filter(|recording| wish.accepts(recording.track.as_ref()))
            .flat_map(|recording| recording.listing_ids.iter().cloned())
            .collect()
    };
    let ids: Vec<String> = wishes.iter().flat_map(|wish| accepted(wish)).collect();
    let sold: HashMap<String, bookclerk_library::CatalogListingRecord> = library
        .catalog_listings(&ids)
        .await?
        .into_iter()
        .filter(|listing| {
            listing.plugin_key == source.plugin_key()
                && (listing.marketplace.is_empty()
                    || listing.marketplace.eq_ignore_ascii_case(region))
        })
        .map(|listing| (listing.id.clone(), listing))
        .collect();
    Ok(wishes
        .into_iter()
        .map(|wish| {
            let mut listed: Vec<_> = accepted(wish)
                .iter()
                .filter_map(|id| sold.get(id))
                .map(|listing| {
                    let other_edition =
                        wish.edition_id.as_deref() != Some(listing.edition_id.as_str());
                    (
                        other_edition,
                        listing.marketplace.is_empty(),
                        listing.id.clone(),
                    )
                })
                .collect();
            listed.sort();
            let ids: Vec<String> = listed.into_iter().map(|(_, _, id)| id).collect();
            (wish_key(wish), ids)
        })
        .filter(|(_, ids)| !ids.is_empty())
        .collect())
}

/// The candidates a store answer's listings read as, in the answer's order.
///
/// # Returns
///
/// `None` when a listing the answer named is not in `listings` (no longer
/// in the pool).
fn candidates_from(
    source: &str,
    hits: &[StoreCallHit],
    listings: &HashMap<String, bookclerk_library::CatalogListingRecord>,
) -> Option<Vec<PooledCandidate>> {
    let now = Utc::now();
    let mut out = Vec::with_capacity(hits.len());
    for hit in hits {
        let listing = listings.get(&hit.listing_id)?;
        let mut candidate = candidate_from_listing(source, listing, now);
        candidate.origin.clone_from(&hit.origin);
        candidate.store_rank = hit.rank_hint;
        out.push(PooledCandidate {
            listing_id: hit.listing_id.clone(),
            candidate,
        });
    }
    Some(out)
}

/// The key a storefront's candidates and cached answers are kept under:
/// its plugin instance id, or its plugin id when it runs no instance.
///
/// Two instances of one storefront plugin can use other accounts or
/// marketplaces, so they never share rows or answers.
#[must_use]
pub fn store_key(source: &dyn ContentSource) -> &str {
    source
        .plugin_instance_id()
        .unwrap_or_else(|| source.plugin_key())
}

/// SHA-256 hex over the store key ([`store_key`]), call kind and query
/// parts (NUL-separated).
fn call_key(store: &str, kind: &str, parts: &[&str]) -> String {
    let mut h = Sha256::new();
    h.update(store.as_bytes());
    h.update([0]);
    h.update(kind.as_bytes());
    for part in parts {
        h.update([0]);
        h.update(part.as_bytes());
    }
    hex::encode(h.finalize())
}

/// What one ranking did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RankReport {
    /// Seeds the feed was ranked against.
    pub scope: SeedScope,
    /// Shelves stored.
    pub shelves: usize,
    /// Stored candidates read.
    pub candidates: usize,
    /// Cards on the stored shelves, after any trimming to fit the budget.
    pub cards: usize,
    /// Bytes of the stored feed as the database counts it (an escaped JSON
    /// string), at most the 192 KiB stored-feed budget.
    pub stored_bytes: usize,
    /// Whether the feed was stored. `false` when every ranking tried was
    /// overtaken by a choice, a rating, a wish, a visibility change or a
    /// newer taste before it could be stored: the stored feed is as it
    /// was, and the next read or event ranks again.
    pub stored: bool,
    /// Whether nothing was ranked because the stored feed was ranked from
    /// exactly what a ranking would read now (the same taste input
    /// revisions, taste, options, policy and candidate fetch): the stored
    /// feed stands as it is, so `stored` is set and nothing was written.
    pub skipped: bool,
    /// Whether the stored shelves differ from the ones stored before
    /// (a digest of its shelves, cards and seeds). An unchanged feed is
    /// still stored under its newer revisions, but open pages are not told
    /// to read it again.
    pub changed: bool,
}

/// Most rankings one call makes when what a ranking read moves under it.
const FEED_RANK_ATTEMPTS: u32 = 3;

/// Ranks one subject's stored candidates into shelves and stores the feed.
///
/// No storefront is called (`include_purchase_hints` is ignored: cards fetch
/// live prices when they scroll into view). Owned titles are filtered again,
/// so a title bought since the fetch drops out.
///
/// A ranking overtaken while it ran (a choice, a rating, a wish, a
/// visibility change or a newer taste) does not store its feed: it would
/// be older than what a ranking started since has stored or will store.
/// It is run again, three times at most; [`RankReport::stored`] says
/// whether one was stored.
///
/// # Arguments
///
/// * `library` - Library store.
/// * `registry` - Unused for network; passed through to ranking.
/// * `subject` - Whose feed to rank.
/// * `opts` - Ranking options; `disabled_shelves` is ignored (applied on read).
///
/// # Errors
///
/// Returns the library read or write error.
pub async fn rank_subject_feed(
    library: &LibraryStore,
    registry: &SourceRegistry,
    subject: &DiscoverSubject,
    opts: &RecommendOptions,
) -> Result<RankReport> {
    let mut attempt = 1;
    loop {
        let report = rank_feed_once(library, registry, subject, opts).await?;
        if report.stored || attempt >= FEED_RANK_ATTEMPTS {
            return Ok(report);
        }
        attempt += 1;
    }
}

/// One ranking of [`rank_subject_feed`]: the feed is stored only while
/// the input revisions read before the taste, and the taste ranked by,
/// still stand ([`LibraryStore::put_discover_feed_if_current`]).
///
/// # Errors
///
/// Returns the library read or write error.
async fn rank_feed_once(
    library: &LibraryStore,
    registry: &SourceRegistry,
    subject: &DiscoverSubject,
    opts: &RecommendOptions,
) -> Result<RankReport> {
    // The stored feed, read once: whether a ranking would read anything
    // new, and which headings keep their shelves.
    let row = library.get_discover_feed(subject).await?;
    let previous_digest = row
        .as_ref()
        .and_then(|row| crate::stored_feed::feed_content_digest(&row.feed_json));
    let before = row.and_then(|row| subject_feed_of(subject, row));
    let previous_shown = before
        .as_ref()
        .and_then(|b| b.scored.as_ref())
        .and_then(|s| s.shown.clone());
    if let Some(before) = &before {
        if ranked_from_current_inputs(library, subject, opts, before).await? {
            return Ok(RankReport {
                stored: true,
                skipped: true,
                changed: false,
                scope: before.scope,
                shelves: before.feed.shelves.len(),
                candidates: 0,
                cards: before.feed.shelves.iter().map(|s| s.items.len()).sum(),
                stored_bytes: 0,
            });
        }
    }
    let (scope, taste, scored) = ranking_taste(library, subject, opts).await?;
    let scored = scored.ranked_with(opts);
    // With storefront candidates turned off, stored rows from before stay
    // out of the feed; rows fetched for another seed scope (before the
    // subject had taste of their own, or after they lost it) do too, except
    // a linked install's cards, which it ranked for the person themselves.
    // Read the fetch time before the rows: a fetch that finishes between
    // the two reads then leaves the feed older than its rows, so the next
    // read ranks again instead of taking stale shelves as current.
    let newest = library.newest_discover_candidate_fetch(subject).await?;
    let stored = if opts.fetch_storefront_candidates {
        library.list_discover_candidates(subject).await?
    } else {
        Vec::new()
    };
    let now = Utc::now();
    // Every candidate read, so a later ranking can tell any of them moved.
    let scored = scored.reading(crate::stored_feed::candidates_digest(&stored, scope, now));
    // And the wishlist queue, read before the ranking reads it: a wish's
    // price can move with no taste revision.
    let queue = library.list_global_request_queue().await?;
    let scored = scored.queued(crate::stored_feed::queue_digest(&queue));
    // The rows may be older than what the subject may see: a card's reason
    // names the follow that brought it, so a hidden one goes here too.
    let visible = bookclerk_control_plane::work_scope_for_subject(library, subject).await?;
    let rows: Vec<StorefrontCandidate> = stored
        .iter()
        .filter(|row| crate::linked::ranked_in(row, scope))
        .filter_map(|row| {
            let mut candidate = candidate_from_stored(row, now);
            if let Some(visible) = &visible {
                candidate.origin = without_hidden_follows(&candidate.origin, visible)?;
            }
            Some(candidate)
        })
        .collect();
    // Titles the library already holds stay out, looked up for these
    // candidates only.
    let OwnedIdentities {
        asins,
        isbns,
        products,
    } = held_among(library, &rows).await?;
    let mut map: HashMap<String, StorefrontCandidate> = HashMap::new();
    for candidate in rows {
        insert_candidate(&mut map, candidate, &asins, &isbns, &products);
    }
    let mut rank_opts = opts.clone();
    rank_opts.include_purchase_hints = false;
    rank_opts.disabled_shelves = Vec::new();
    // In a fixed order, so ties rank alike each time and a ranking from
    // the same inputs stores the same shelves.
    let mut candidates: Vec<StorefrontCandidate> = map.into_values().collect();
    candidates.sort_by(|a, b| (&a.source, &a.product_id).cmp(&(&b.source, &b.product_id)));
    // The wishes that may head a shelf: each card is measured against
    // them, so a wish's shelf can hold books like it by other people.
    let wishes = taste.shelf.wish_works();
    let crate::recommend::RankedCandidates {
        recommendations: recs,
        missing_vectors,
    } = rank_candidates(
        library,
        registry,
        &taste.languages,
        crate::recommend::TasteToRank {
            scores: taste.scores,
            semantic: taste.profile,
            wishes: &wishes,
        },
        candidates,
        &rank_opts,
    )
    .await?;
    // Texts it ranked with no vector: once they can have one, the next
    // ranking does not reuse this feed.
    let scored = scored.lacking_vectors(missing_vectors);
    let shelf = taste.shelf;
    // The headings the stored feed shows keep their shelves while they
    // still fit the taste, so a ranking does not swap rows for small moves.
    let previous: Vec<String> = before
        .map(|stored| stored.feed.shelves.into_iter().map(|s| s.id).collect())
        .unwrap_or_default();
    let feeds = feed_shelves(library, &opts.region, &stored).await;
    // And the feed shelves: another patron's fetch can refresh a feed's
    // ranks without moving anything this subject's fetch wrote.
    let scored = scored.listing(crate::stored_feed::feed_shelves_digest(&feeds));
    let mut feed = feed_from_recommendations(
        &recs,
        &shelf,
        &rank_opts,
        crate::shelves::ShelfLayout::DISCOVER,
        &previous,
        &feeds,
    );
    // Cards keep only what is personal to the subject; catalog metadata the
    // pool holds is joined back when the page reads the feed.
    let pool = CandidatePool::from_rows(&stored);
    let json = encode_stored_feed(&mut feed, &pool, Some(&scored), STORED_FEED_MAX_BYTES).map_err(
        |e| crate::error::DiscoverError::message(format!("encode the discover feed: {e}")),
    )?;
    // The cards kept, as the stored context records them.
    let shown = crate::stored_feed::shown_digest(&feed, &pool);
    // Open pages read the feed again only when its shelves, or what the
    // pool shows on their cards (a cover, a price), changed.
    let changed = previous_digest.is_none()
        || crate::stored_feed::feed_content_digest(&json) != previous_digest
        || previous_shown.as_deref() != Some(shown.as_str());
    // A ranking always names its taste and the revisions it read at.
    let written = match scored.guard() {
        Some(guard) => {
            library
                .put_discover_feed_if_current(subject, &json, scope, newest, &guard, changed)
                .await?
        }
        None => false,
    };
    let stored_bytes = serde_json::to_string(&json).map_or(json.len(), |escaped| escaped.len());
    Ok(RankReport {
        stored: written,
        skipped: false,
        changed: written && changed,
        scope,
        shelves: feed.shelves.len(),
        candidates: stored.len(),
        cards: feed.shelves.iter().map(|s| s.items.len()).sum(),
        stored_bytes,
    })
}

/// The queue entries a stored feed's wish cards show.
///
/// Only those entries are judged against the library: a held narration
/// beside a shown dramatisation wish is already settled and must not make
/// every check fail. A stored card keeps no recording, so it names its
/// entry by the wish it was built from (`request_uuid`, one of the entry's
/// `sample_uuids`), and also names the wishes for other recordings folded
/// into it (`folded_request_uuids`); a card without a wish names every
/// entry of its work.
///
/// # Arguments
///
/// * `cards` - The stored feed's cards.
/// * `queue` - The current request queue.
///
/// # Returns
///
/// The entries the wish cards show.
fn shown_queue_entries<'a>(
    cards: impl IntoIterator<Item = &'a crate::recommend::Recommendation>,
    queue: Vec<GlobalQueueEntry>,
) -> Vec<GlobalQueueEntry> {
    let mut works = std::collections::BTreeSet::new();
    let mut uuids = std::collections::BTreeSet::new();
    for card in cards.into_iter().filter(|c| c.from_request) {
        // Wishes for other recordings folded into the card count too.
        uuids.extend(card.folded_request_uuids.iter().map(String::as_str));
        match (&card.request_uuid, &card.work_id) {
            (Some(uuid), _) => {
                uuids.insert(uuid.as_str());
            }
            (None, Some(work)) => {
                works.insert(work.as_str());
            }
            (None, None) => {}
        }
    }
    queue
        .into_iter()
        .filter(|entry| {
            works.contains(entry.work_id.as_str())
                || entry
                    .sample_uuids
                    .iter()
                    .any(|u| uuids.contains(u.as_str()))
        })
        .collect()
}

/// Whether the library now satisfies a wish a stored feed's cards show:
/// one of `shown` (from [`shown_queue_entries`]) is among the `satisfied`
/// entry keys. A satisfied entry no card shows (a sibling the ranking left
/// out because it was already held) does not count.
///
/// # Arguments
///
/// * `shown` - The queue entries the stored wish cards show.
/// * `satisfied` - Entry keys of queue entries the library satisfies.
///
/// # Returns
///
/// True when the feed is stale because of a wish it shows.
fn shown_wish_satisfied(
    shown: &[GlobalQueueEntry],
    satisfied: &std::collections::BTreeSet<String>,
) -> bool {
    shown
        .iter()
        .any(|entry| satisfied.contains(&entry.entry_key()))
}

/// Whether `stored` was ranked from exactly what a ranking would read
/// now, so ranking again would store the same feed: it names the subject's
/// taste input revisions as they stand, the active taste (still activated
/// at those revisions and young enough to serve), this release's policy,
/// options that digest alike and the newest candidate fetch, and none of
/// its cards is a book the library holds now.
///
/// Anything it cannot tell (a feed stored before it recorded these) reads
/// as moved, and the subject is ranked.
///
/// # Errors
///
/// Returns the library read error.
async fn ranked_from_current_inputs(
    library: &LibraryStore,
    subject: &DiscoverSubject,
    opts: &RecommendOptions,
    stored: &StoredSubjectFeed,
) -> Result<bool> {
    let Some(scored) = &stored.scored else {
        return Ok(false);
    };
    let Some(inputs) = scored.inputs else {
        return Ok(false);
    };
    if scored.ranking_policy != crate::RANKING_POLICY_VERSION
        || scored.ranked_with.as_deref()
            != Some(crate::stored_feed::ranking_options_digest(opts).as_str())
    {
        return Ok(false);
    }
    // Ranked while some texts had no vector (the model was away or ran out
    // of time): ranked again once this node can make them, or once another
    // ranking or node stored one.
    if !scored.missing_vectors.is_empty() {
        let vectors = &opts.vectors;
        let can_embed = match &vectors.embedder {
            Some(embedder) => embedder.lock().await.space().same_as(&vectors.space),
            None => false,
        };
        if can_embed
            || !library
                .vectors(
                    bookclerk_library::VECTOR_KIND_TEXT,
                    &vectors.space,
                    &scored.missing_vectors,
                )
                .await?
                .is_empty()
        {
            return Ok(false);
        }
    }
    let fence = library.taste_input_fence(subject).await?;
    if inputs != fence {
        return Ok(false);
    }
    let Some(row) = library.get_discover_taste(subject).await? else {
        return Ok(false);
    };
    if scored.profile_revision != Some(row.revision.get())
        || row.input_fence != Some(fence)
        || row.seed_scope != stored.scope
        || !is_fresh(row.computed_at, Utc::now())
    {
        return Ok(false);
    }
    if library.newest_discover_candidate_fetch(subject).await? != stored.candidates_fetched_at {
        return Ok(false);
    }
    // What the pool shows on the cards (metadata, and prices that age out
    // of the pool) is read now as a ranking would read it.
    let Some(shown) = scored.shown.as_deref() else {
        return Ok(false);
    };
    let rows = if opts.fetch_storefront_candidates {
        library.list_discover_candidates(subject).await?
    } else {
        Vec::new()
    };
    if crate::stored_feed::shown_digest(&stored.feed, &CandidatePool::from_rows(&rows)) != shown {
        return Ok(false);
    }
    // Every candidate the ranking read, shown or not: an author, a series
    // or a price that moved on any of them, a row deleted, or rows a fetch
    // wrote before it stopped partway, can move the shelves.
    let read = crate::stored_feed::candidates_digest(&rows, stored.scope, Utc::now());
    if scored.candidates.as_deref() != Some(read.as_str()) {
        return Ok(false);
    }
    // The store feed shelves it read: a feed refreshed by another
    // patron's fetch can reorder a shelf.
    let feeds = feed_shelves(library, &opts.region, &rows).await;
    let listed = crate::stored_feed::feed_shelves_digest(&feeds);
    if scored.feeds.as_deref() != Some(listed.as_str()) {
        return Ok(false);
    }
    // The wishlist queue it ranked: a wish's store price can move without
    // moving any taste revision.
    let queue = library.list_global_request_queue().await?;
    if scored.queue.as_deref() != Some(crate::stored_feed::queue_digest(&queue).as_str()) {
        return Ok(false);
    }
    // A book bought since moves none of these revisions: the feed's own
    // cards are checked against the library, as a ranking would.
    let (mut asins, mut isbns, mut products) = (Vec::new(), Vec::new(), Vec::new());
    let mut works = std::collections::BTreeSet::new();
    for card in stored.feed.shelves.iter().flat_map(|s| &s.items) {
        // A wish's card stays while the library lacks the recording it
        // names, even when another recording of its work is held; the
        // queue check below judges those.
        if !card.from_request {
            works.extend(card.work_id.clone());
        }
        asins.extend(card.asin.clone());
        if let Some(isbn) = card.isbn.as_deref() {
            isbns.push(isbn.to_string());
            let canonical = bookclerk_enrich::canonicalize_isbn(isbn);
            if !canonical.is_empty() {
                isbns.push(canonical);
            }
        }
        if let Some(product) = &card.candidate_product_id {
            asins.push(product.clone());
            isbns.push(product.clone());
            products.push(product.clone());
        }
    }
    let held = library.held_identifiers(&asins, &isbns, &products).await?;
    if !(held.asins.is_empty() && held.isbns.is_empty() && held.product_ids.is_empty()) {
        return Ok(false);
    }
    // Another recording of a shown work moves no card identifier either:
    // a ranking drops every store card whose work the library now holds,
    // and every wish card the library now satisfies.
    let shown_wishes =
        shown_queue_entries(stored.feed.shelves.iter().flat_map(|s| &s.items), queue);
    let satisfied = crate::recommend::satisfied_queue_entries(library, &shown_wishes).await?;
    if shown_wish_satisfied(&shown_wishes, &satisfied) {
        return Ok(false);
    }
    let works: Vec<String> = works.into_iter().collect();
    Ok(library.held_works(&works).await?.is_empty())
}

/// Loads `subject`'s taste from the library and stores it, so the next
/// ranking reads it: what a candidate fetch does first, for a fetch that
/// calls no storefront (`storefront_candidates = false`), whose taste
/// events must still refresh the ranking.
///
/// # Errors
///
/// Returns the library read or write error.
pub async fn refresh_subject_taste(
    library: &LibraryStore,
    subject: &DiscoverSubject,
    opts: &RecommendOptions,
) -> Result<()> {
    let fenced = FencedTaste::load(library, subject, opts).await?;
    store_taste(library, subject, fenced, opts).await?;
    Ok(())
}

/// The seed works of `taste` as a profile is built from them: how much
/// each counts and what it is evidence of.
///
/// A book counts as [`crate::recommend::seed_weights`] says; an open wish
/// counts at least [`crate::taste_axes::WISH_SEED_WEIGHT`] (a wish for a
/// book they already finished adds nothing to it). A book that is the
/// household's and not the subject's own (blended in while they have few
/// of their own, or all of them for a member with nothing of their own
/// yet) is marked so, and a reader can keep it from being called theirs.
pub(crate) fn profile_seeds(
    subject: &DiscoverSubject,
    taste: &SubjectTaste,
) -> std::collections::BTreeMap<String, crate::taste_profile::ProfileSeed> {
    use crate::taste_profile::{Evidence, ProfileSeed};
    let mut seeds: std::collections::BTreeMap<String, ProfileSeed> =
        crate::recommend::seed_weights(&taste.books, &taste.weights, &taste.listening)
            .into_iter()
            .map(|(work, weight)| {
                (
                    work,
                    ProfileSeed {
                        weight,
                        evidence: Vec::new(),
                        age: 0,
                        first_age: 0,
                    },
                )
            })
            .collect();
    // The household's own taste is the operator's; anyone else reading
    // the household's has it on loan.
    let borrowed =
        taste.scope == SeedScope::Household && !matches!(subject, DiscoverSubject::Operator);
    for book in &taste.books {
        let Some(seed) = seeds.get_mut(&book.work_id) else {
            continue;
        };
        if borrowed || taste.weights.contains_key(&book.work_id) {
            seed.note(Evidence::Household);
            continue;
        }
        seed.note(Evidence::Held);
        if book.is_finished {
            seed.note(Evidence::Finished);
        }
        if book.rating_overall.is_some_and(|rating| rating >= 3.0) {
            seed.note(Evidence::Rated);
        }
    }
    for row in &taste.listening {
        let Some(seed) = row.work_id.as_ref().and_then(|work| seeds.get_mut(work)) else {
            continue;
        };
        if !seed.evidence.contains(&Evidence::Household) {
            seed.note(Evidence::Listened);
        }
    }
    for work in &taste.wish_work_ids {
        let seed = seeds.entry(work.clone()).or_default();
        seed.weight = seed.weight.max(crate::taste_axes::WISH_SEED_WEIGHT);
        seed.note(if borrowed {
            Evidence::Household
        } else {
            Evidence::Wished
        });
    }
    // A visit counts only for a work nothing else is known about, and all
    // of them together for less than one wish, so what Discover happened
    // to show cannot steer what it shows next.
    let visited: Vec<&String> = taste
        .visited_work_ids
        .iter()
        .filter(|work| !seeds.contains_key(*work))
        .collect();
    let each = crate::taste_axes::visit_seed_weight(visited.len());
    for work in visited {
        let seed = seeds.entry(work.clone()).or_default();
        seed.weight = each;
        seed.note(Evidence::Visited);
    }
    // How new each seed's signal is: its newest purchase, listen or wish,
    // and when it first showed up: the oldest of them.
    let mut newest: HashMap<String, DateTime<Utc>> = HashMap::new();
    let mut first: HashMap<String, DateTime<Utc>> = HashMap::new();
    let mut saw = |work: &str, at: Option<DateTime<Utc>>| {
        let Some(at) = at.filter(|_| seeds.contains_key(work)) else {
            return;
        };
        let slot = newest.entry(work.to_string()).or_insert(at);
        *slot = (*slot).max(at);
        let slot = first.entry(work.to_string()).or_insert(at);
        *slot = (*slot).min(at);
    };
    for book in &taste.books {
        saw(&book.work_id, book.purchased_at);
    }
    for row in &taste.listening {
        if let Some(work) = &row.work_id {
            saw(work, row.last_listened_at);
        }
    }
    for work in &taste.wish_work_ids {
        saw(work, taste.wished_at.get(work).copied());
    }
    let ages = seed_ages(&newest);
    let first_ages = seed_ages(&first);
    let undated = newest.len();
    for (work, seed) in &mut seeds {
        seed.age = ages.get(work).copied().unwrap_or(undated);
        seed.first_age = first_ages.get(work).copied().unwrap_or(undated);
    }
    seeds
}

/// When each work of `wishes` was last wished for: the newest of the
/// wishes that name it.
fn wish_times<'a>(
    wishes: impl Iterator<Item = &'a bookclerk_library::TitleRequestRecord>,
) -> HashMap<String, DateTime<Utc>> {
    let mut times: HashMap<String, DateTime<Utc>> = HashMap::new();
    for wish in wishes.filter(|wish| !wish.work_id.is_empty()) {
        let at = times.entry(wish.work_id.clone()).or_insert(wish.created_at);
        *at = (*at).max(wish.created_at);
    }
    times
}

/// How many seed works have a newer signal than each dated one: 0 for
/// the newest; works of one moment share a place.
///
/// # Arguments
///
/// * `newest` - The time of each dated work's newest signal (or, for
///   when works first showed up, its oldest).
pub(crate) fn seed_ages(newest: &HashMap<String, DateTime<Utc>>) -> HashMap<String, usize> {
    let mut times: Vec<DateTime<Utc>> = newest.values().copied().collect();
    times.sort_unstable_by(|a, b| b.cmp(a));
    newest
        .iter()
        .map(|(work, at)| (work.clone(), times.partition_point(|time| time > at)))
        .collect()
}

/// Version of the rules a ranking scores by beside the profile: how
/// evidence becomes seed weights, the library's share, what a low rating
/// does, what a candidate's genres add, which languages the reader listens
/// in, how a dramatisation counts and how a shelf's row is shared between
/// interests. Part of a taste's input digest, so a
/// release that weighs evidence another way builds every taste again.
pub const RANKING_POLICY_VERSION: u32 = 7;

/// How often a taste is built before its store gives up: once, and again
/// each time its inputs changed or another builder published while it
/// was built.
const TASTE_PUBLISH_ATTEMPTS: usize = 3;

/// `value` as text that is the same for the same content: an object's
/// keys in order and a list of strings sorted (the sets of a taste are
/// stored as such lists, in no order of their own).
fn canonical_json(value: &serde_json::Value, out: &mut String) {
    use serde_json::Value;
    match value {
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {
            out.push_str(&value.to_string());
        }
        Value::Array(items) => {
            let mut parts: Vec<String> = items
                .iter()
                .map(|item| {
                    let mut text = String::new();
                    canonical_json(item, &mut text);
                    text
                })
                .collect();
            if items.iter().all(Value::is_string) {
                parts.sort_unstable();
            }
            out.push('[');
            out.push_str(&parts.join(","));
            out.push(']');
        }
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort_unstable();
            out.push('{');
            for (at, key) in keys.into_iter().enumerate() {
                if at > 0 {
                    out.push(',');
                }
                out.push_str(&Value::String(key.clone()).to_string());
                out.push(':');
                canonical_json(&map[key], out);
            }
            out.push('}');
        }
    }
}

/// Everything one build of a taste consumes, read once, and its digest.
///
/// The stored taste and the profile are made from these values and the
/// digest is taken over the same values, so the digest names what the
/// build was made of and nothing else.
struct BuildInputs {
    /// Digest of everything below.
    digest: TasteInputDigest,
    /// The taste's stored form, uncut: liked authors, narrators, genres
    /// and series, shelf context, wish titles and store accounts.
    stored: StoredTaste,
    /// The seed works, how much each counts and what it is evidence of.
    seeds: std::collections::BTreeMap<String, crate::taste_profile::ProfileSeed>,
    /// What the profile is built from; `None` without a model's vectors.
    profile: Option<crate::taste_profile::ProfileInputs>,
}

impl BuildInputs {
    /// Reads what a build of `taste` consumes beyond `taste` itself (the
    /// seed works' vectors and what naming knows of them) and digests all
    /// of it: the versions of the rules, whose taste it is and in which
    /// scope, the stored taste (which is where an author's, a narrator's
    /// and a series' weight, a work left out, a hidden work, a low rating
    /// and the library setting show), each seed work with its weight and
    /// evidence, the wishes and the titles the stores are asked about for
    /// them, the store accounts, the space, and each profile seed's vector
    /// stamp and naming metadata.
    ///
    /// Two reads of an unchanged library give the same digest; nothing in
    /// it depends on the order rows or map entries were read in.
    ///
    /// # Errors
    ///
    /// Returns the library read error, or an encoding error.
    async fn read(
        library: &LibraryStore,
        subject: &DiscoverSubject,
        taste: &SubjectTaste,
        opts: &RecommendOptions,
    ) -> Result<Self> {
        let stored = StoredTaste::of(taste);
        let seeds = profile_seeds(subject, taste);
        let profile = if opts.embeddings_enabled && !crate::embed::is_stand_in(&opts.vectors.space)
        {
            Some(
                crate::taste_profile::ProfileInputs::read(library, &opts.vectors.space, &seeds)
                    .await?,
            )
        } else {
            None
        };
        let mut digest = Sha256::new();
        let mut line = |text: &str| {
            digest.update(text.as_bytes());
            digest.update([0]);
        };
        line("taste-inputs");
        line(&format!(
            "{RANKING_POLICY_VERSION} {} {} {}",
            crate::taste_profile::CALIBRATION_VERSION,
            crate::embed::EMBED_TEXT_FORMAT,
            crate::stored_taste::STORED_TASTE_FORMAT,
        ));
        line(&format!("{subject:?} {:?}", taste.scope));
        let value = serde_json::to_value(&stored).map_err(|e| {
            crate::error::DiscoverError::message(format!("digest the discover taste: {e}"))
        })?;
        let mut text = String::new();
        canonical_json(&value, &mut text);
        line(&text);
        for (work, seed) in &seeds {
            line(&format!(
                "seed {work} {:016x} {:?} {} {}",
                seed.weight.to_bits(),
                seed.evidence,
                seed.age,
                seed.first_age
            ));
        }
        let mut wishes: Vec<&String> = taste.wish_work_ids.iter().collect();
        wishes.sort_unstable();
        for work in wishes {
            line(&format!("wish {work}"));
        }
        // What the stores are asked about for the wishes, in the order
        // they are asked.
        for wish in &taste.wishlist {
            line(&format!("wish seed {:?} {:?}", wish.seed, wish.categories));
        }
        if let Some(profile) = &profile {
            let space = &opts.vectors.space;
            line(&format!(
                "space {} {} {}",
                space.model, space.revision, space.packs
            ));
            for text in profile.digest_lines() {
                line(&text);
            }
        }
        Ok(Self {
            digest: TasteInputDigest::new(hex::encode(digest.finalize())),
            stored,
            seeds,
            profile,
        })
    }
}

/// A subject's taste as loaded, with the input revisions read just before
/// the load: whatever the load read is at least that new.
#[derive(Debug, Clone)]
struct FencedTaste {
    /// The input revisions before the load.
    read_at: TasteInputFence,
    /// The taste.
    taste: SubjectTaste,
}

impl FencedTaste {
    /// Reads the input revisions, then loads `subject`'s taste.
    ///
    /// # Errors
    ///
    /// Returns the library read error.
    async fn load(
        library: &LibraryStore,
        subject: &DiscoverSubject,
        opts: &RecommendOptions,
    ) -> Result<Self> {
        let read_at = library.taste_input_fence(subject).await?;
        let taste = load_subject_taste(library, subject, opts).await?;
        Ok(Self { read_at, taste })
    }
}

/// Builds `fenced`'s taste and publishes it as `subject`'s taste, with
/// its profile, unless something it was built from changed meanwhile.
///
/// With a model's vectors (`opts` names the space), the taste's seed works
/// and wishes are grouped into the axes of a profile first
/// ([`crate::taste_profile`]), each measured from the taste's own works.
/// Works the model has not embedded yet join at the next store; while
/// most of them have no vector, the next ranking stores the taste again
/// ([`StoredTaste::serves`]).
///
/// The taste is published as one generation
/// ([`LibraryStore::publish_discover_taste`]): a reader sees the earlier
/// taste or this one whole. The store activates it only while the
/// revisions of people's decisions (taste choices, what patrons may see,
/// ratings, wishes, listening and account links) still read as they did
/// when its inputs were last verified, checked by the statement that
/// activates. When any input revision moved since the build began, the
/// inputs are read once more and the generation is withdrawn if their
/// digest ([`BuildInputs`]) is no longer the one this build was made of.
/// It is withdrawn too when another builder published first.
///
/// # Returns
///
/// The stored taste and the revision it became active as, or `None` when
/// the generation was withdrawn and the stored taste is as it was.
///
/// # Errors
///
/// Returns the library read or write error, or an encoding error.
async fn publish_taste(
    library: &LibraryStore,
    subject: &DiscoverSubject,
    fenced: &FencedTaste,
    opts: &RecommendOptions,
) -> Result<Option<(StoredTaste, TasteRevision)>> {
    let taste = &fenced.taste;
    let row = library.get_discover_taste(subject).await?;
    let base = TasteBase::of(row.as_ref());
    let inputs = BuildInputs::read(library, subject, taste, opts).await?;
    let mut stored = inputs.stored;
    if let Some(profile) = inputs.profile {
        // The stored profile's interests are where the grouping starts,
        // and an axis that continues one of them keeps its id.
        let earlier = row
            .as_ref()
            .and_then(StoredTaste::read)
            .and_then(|taste| taste.profile);
        let built = profile.build(&opts.vectors.space, &inputs.seeds, earlier.as_ref());
        stored.profile = Some(match earlier {
            Some(earlier) => built.continuing(&earlier),
            None => built,
        });
    }
    // The cell is one bind of one statement: sized to what the database's
    // statements carry, so a database with small statements keeps the
    // heaviest part of it. The profile is never cut.
    let budget = taste_budget(library.db_capabilities().max_payload_bytes);
    let encoding = |e: serde_json::Error| {
        crate::error::DiscoverError::message(format!("encode the discover taste: {e}"))
    };
    let json = stored.encode(budget).map_err(encoding)?;
    let profile_json = stored
        .profile
        .as_ref()
        .map(crate::taste_profile::SemanticProfile::encode)
        .transpose()
        .map_err(encoding)?;
    let publication = TastePublication {
        taste_json: &json,
        profile_json: profile_json.as_deref(),
        scope: taste.scope,
        built_from: inputs.digest,
        built_at: fenced.read_at,
    };
    // What the build read, read again: asked only when an input revision
    // moved, and the store compares the two digests.
    let current = || async {
        let unavailable = |e: crate::error::DiscoverError| match e {
            crate::error::DiscoverError::Library(e) => e,
            crate::error::DiscoverError::Enrich(_)
            | crate::error::DiscoverError::Http(_)
            | crate::error::DiscoverError::Embed(_)
            | crate::error::DiscoverError::Message(_) => {
                bookclerk_library::LibraryError::Unavailable(e.to_string())
            }
        };
        let now = load_subject_taste(library, subject, opts)
            .await
            .map_err(unavailable)?;
        Ok(BuildInputs::read(library, subject, &now, opts)
            .await
            .map_err(unavailable)?
            .digest)
    };
    let published = library
        .publish_discover_taste(subject, base, publication, current)
        .await?;
    Ok(match published {
        TastePublished::Active(revision) => Some((stored, revision)),
        TastePublished::Superseded | TastePublished::InputsChanged => None,
    })
}

/// Stores `fenced`'s taste as `subject`'s taste ([`publish_taste`]),
/// loading and building it again when what it was built from changed
/// meanwhile or another builder published first.
///
/// # Returns
///
/// The taste that was stored, as loaded and as stored (`fenced`'s own
/// unless it had to be loaded again), and the revision it became active
/// as.
///
/// # Errors
///
/// Returns the library read or write error, an encoding error, or an
/// error when the taste's inputs changed under every attempt; the taste
/// stored before is then still the active one.
async fn store_taste(
    library: &LibraryStore,
    subject: &DiscoverSubject,
    mut fenced: FencedTaste,
    opts: &RecommendOptions,
) -> Result<(SubjectTaste, StoredTaste, TasteRevision)> {
    for attempt in 0..TASTE_PUBLISH_ATTEMPTS {
        if attempt > 0 {
            fenced = FencedTaste::load(library, subject, opts).await?;
        }
        if let Some((stored, revision)) = publish_taste(library, subject, &fenced, opts).await? {
            return Ok((fenced.taste, stored, revision));
        }
    }
    Err(crate::error::DiscoverError::message(
        "the discover taste changed each time it was built; the next ranking builds it again",
    ))
}

/// `taste` with each axis of its profile counting as the person asked
/// ([`crate::taste_profile::SemanticProfile::weighing_choices`]).
fn weighed(mut taste: StoredTaste, choices: &bookclerk_library::TasteChoices) -> StoredTaste {
    taste.profile = taste
        .profile
        .map(|profile| profile.weighing_choices(choices));
    taste
}

/// The taste a ranking uses: the subject's stored taste while it was
/// activated at the input revisions that stand now
/// ([`LibraryStore::taste_input_fence`]), decodes and serves the space,
/// otherwise loaded from the library and stored again. Either way its
/// axes count as the person asks now: the choices are read after the
/// taste is settled, so the returned context names the profile and the
/// choices this ranking really used.
///
/// Freshness is a comparison of revisions, not of clocks: a choice, a
/// rating, a wish, a visibility change, a scan or a new vector each move
/// a revision, and a taste activated before the move is built again. The
/// one clock left is an upper age ([`stored_taste_max_age`]), a backstop
/// for the few writes that move no revision.
///
/// # Errors
///
/// Returns the library read or write error.
async fn ranking_taste(
    library: &LibraryStore,
    subject: &DiscoverSubject,
    opts: &RecommendOptions,
) -> Result<(SeedScope, StoredTaste, ScoringContext)> {
    // Read before the stored taste, and before the library if it is
    // loaded: neither can be older than the fence.
    let fenced_at = library.taste_input_fence(subject).await?;
    if let Some(row) = library.get_discover_taste(subject).await? {
        let current = row.input_fence == Some(fenced_at);
        if current && is_fresh(row.computed_at, Utc::now()) {
            // A taste stored before the model served, in another space
            // or while the library was still being embedded, has no
            // profile to rank by: build it again, as when it is stale.
            let serves =
                |taste: &StoredTaste| !opts.embeddings_enabled || taste.serves(&opts.vectors.space);
            if let Some(taste) = StoredTaste::read(&row).filter(serves) {
                let choices = library.taste_choices(subject).await?;
                let scored = ScoringContext::of(Some(row.revision), &choices).read_at(fenced_at);
                return Ok((row.seed_scope, weighed(taste, &choices), scored));
            }
        }
    }
    let fenced = FencedTaste {
        read_at: fenced_at,
        taste: load_subject_taste(library, subject, opts).await?,
    };
    let (taste, stored, revision) = store_taste(library, subject, fenced, opts).await?;
    // After the build, which can take a while: the choices as they are
    // when the ranking starts.
    let choices = library.taste_choices(subject).await?;
    let scored = ScoringContext::of(Some(revision), &choices).read_at(fenced_at);
    Ok((taste.scope, weighed(stored, &choices), scored))
}

/// The identifiers among `candidates` that belong to titles the library
/// holds, in the shape [`insert_candidate`] filters by.
///
/// # Errors
///
/// Returns the library read error.
async fn held_among(
    library: &LibraryStore,
    candidates: &[StorefrontCandidate],
) -> Result<OwnedIdentities> {
    let mut asins: Vec<String> = Vec::new();
    let mut isbns: Vec<String> = Vec::new();
    let mut products: Vec<String> = Vec::new();
    for c in candidates {
        asins.extend(c.asin.clone());
        if let Some(isbn) = c.isbn.as_deref() {
            isbns.push(isbn.to_string());
            let canonical = bookclerk_enrich::canonicalize_isbn(isbn);
            if !canonical.is_empty() {
                isbns.push(canonical);
            }
        }
        // A product id is also checked as an ASIN and an ISBN, as
        // `candidate_is_owned` does.
        asins.push(c.product_id.clone());
        isbns.push(c.product_id.clone());
        products.push(c.product_id.clone());
    }
    let held = library.held_identifiers(&asins, &isbns, &products).await?;
    Ok(OwnedIdentities {
        asins: held.asins.into_iter().collect(),
        isbns: held.isbns.into_iter().collect(),
        products: held.product_ids.into_iter().collect(),
    })
}

/// How a stored feed stands against what it would be ranked by now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FeedStanding {
    /// Ranked by the subject's taste, choices, evidence and visibility
    /// rules as they are, under this release's policy.
    Current,
    /// Ranked by an earlier taste, earlier choices, earlier evidence or an
    /// earlier release's policy: still theirs to see, and to be ranked
    /// again.
    Outdated,
    /// Ranked before a visibility rule or a membership changed, or by
    /// nothing that says when: it may hold what the subject may no longer
    /// see, in a card or in a reason, so it is not shown, and is ranked
    /// again.
    Withheld,
}

impl FeedStanding {
    /// How a feed scored by `scored` stands, with the subject's taste
    /// input revisions at `now` and their active taste at `profile`.
    ///
    /// The catalog's revisions are not compared: a scan moves them many
    /// times a second, the next ranking builds the taste again when they
    /// moved, and what a card shows of the catalog is read when the feed
    /// is.
    #[must_use]
    pub fn of(
        scored: Option<&ScoringContext>,
        now: &bookclerk_library::TasteInputFence,
        profile: Option<bookclerk_library::TasteRevision>,
    ) -> Self {
        let Some((scored, at)) = scored.and_then(|scored| Some((scored, scored.inputs?))) else {
            return Self::Withheld;
        };
        if at.scope != now.scope {
            return Self::Withheld;
        }
        let same_taste =
            scored.profile_revision == profile.map(bookclerk_library::TasteRevision::get);
        if at.same_decisions(now)
            && same_taste
            && scored.ranking_policy == crate::RANKING_POLICY_VERSION
        {
            Self::Current
        } else {
            Self::Outdated
        }
    }
}

/// How `feed` stands now ([`FeedStanding`]): two small reads, made on
/// each read of a feed, so a feed ranked before a change is seen as such
/// whether or not the event that should have ranked it again arrived.
///
/// # Errors
///
/// Returns the library read error; the caller then shows no feed.
pub async fn feed_standing(
    library: &LibraryStore,
    subject: &DiscoverSubject,
    feed: &StoredSubjectFeed,
) -> Result<FeedStanding> {
    let now = library.taste_input_fence(subject).await?;
    let profile = library.discover_taste_revision(subject).await?;
    Ok(FeedStanding::of(feed.scored.as_ref(), &now, profile))
}

/// One subject's stored feed, ready for the page.
#[derive(Debug, Clone)]
pub struct StoredSubjectFeed {
    /// The shelves, without the subject's hidden ones.
    pub feed: DiscoverFeed,
    /// Seeds the feed was ranked from.
    pub scope: SeedScope,
    /// When it was ranked.
    pub computed_at: DateTime<Utc>,
    /// Newest storefront fetch it used, when any.
    pub candidates_fetched_at: Option<DateTime<Utc>>,
    /// What it was scored by; `None` for a feed stored before feeds
    /// recorded it.
    pub scored: Option<ScoringContext>,
    /// For a [`FeedWindow::Shelf`] read, a digest of the ranking time and
    /// the whole shelf's order under the window's sort and the reader's
    /// scope: two pages join up only when it is the same. A catalog
    /// refresh that changes a date or runtime can reorder a sorted shelf
    /// without a new ranking, and changes it. `None` for a rows read.
    pub shelf_order: Option<String>,
}

/// Which part of a stored feed a read returns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FeedWindow {
    /// Every shelf, each cut to its first `n` titles (the page's rows).
    Rows(usize),
    /// One shelf's See all page: the shelf `id`, ordered by `sort`, titles
    /// `offset..offset + limit`.
    Shelf {
        /// The shelf's id.
        id: String,
        /// How its titles are ordered.
        sort: crate::shelves::ShelfSort,
        /// Titles to skip.
        offset: usize,
        /// Most titles to return.
        limit: usize,
    },
}

/// Reads one subject's stored feed, drops their hidden shelves, keeps the
/// part `window` names and joins each card's catalog metadata from the
/// candidate pool.
///
/// With a `scope`, cards outside it go, and so does each shelf whose
/// heading is named only from works it hides
/// ([`drop_hidden_seed_shelves`]), before the first screens are handed out
/// again across the remaining shelves.
///
/// The stored feed keeps card references and what is personal to the
/// subject; the description, cover and other metadata of the subject's
/// listings are read from the pool here, in chunks that stay under the
/// database plugin's result limit. Each shelf's `total` is how many
/// titles it holds once `scope` has had its say, before the window cuts it.
///
/// # Arguments
///
/// * `library` - Library store.
/// * `subject` - Whose feed to read.
/// * `disabled_shelves` - Shelf kinds the subject hides.
/// * `window` - The rows, or one shelf's page.
/// * `scope` - What the reader may see, for a scoped patron: cards outside
///   it are dropped before the window is cut, so a row still fills.
///
/// # Returns
///
/// `None` when the subject has no stored feed yet, or it does not decode
/// (written by another release); the caller then shows placeholders and
/// queues a ranking.
///
/// # Errors
///
/// Returns the library read error.
pub async fn stored_subject_feed(
    library: &LibraryStore,
    subject: &DiscoverSubject,
    disabled_shelves: &[String],
    window: &FeedWindow,
    scope: Option<&bookclerk_library::WorkScope>,
) -> Result<Option<StoredSubjectFeed>> {
    let Some(mut stored) = stored_subject_feed_state(library, subject).await? else {
        return Ok(None);
    };
    stored
        .feed
        .shelves
        .retain(|shelf| !shelf_is_disabled(&shelf.id, disabled_shelves));
    // Without a scope, one shelf's page needs only that shelf; with one,
    // every shelf is filtered first so the first screens can be handed out
    // again across the page, as the ranking did.
    let only_shelf = |feed: &mut DiscoverFeed| {
        if let FeedWindow::Shelf { id, .. } = window {
            feed.shelves.retain(|shelf| &shelf.id == id);
        }
    };
    if scope.is_none() {
        only_shelf(&mut stored.feed);
    }
    // A scope judges cards by their metadata, and a sort compares it, so
    // both need the whole shelf joined; otherwise only what is returned is.
    let join_first = scope.is_some() || matches!(window, FeedWindow::Shelf { .. });
    let mut pool = None;
    if join_first {
        pool = join_stored_feed(library, subject, &mut stored.feed, PoolRead::Whole).await?;
        if let Some(scope) = scope {
            stored.feed.retain_in_scope(scope);
            // A heading named from works the scope now hides goes before
            // the first screens are handed out again, so it claims none.
            drop_hidden_seed_shelves(library, &mut stored.feed, scope).await?;
            crate::shelves::reopen_first_screens(&mut stored.feed);
            only_shelf(&mut stored.feed);
        }
    }
    for shelf in &mut stored.feed.shelves {
        shelf.total = shelf.items.len();
        match window {
            FeedWindow::Rows(n) => shelf.items.truncate(*n),
            FeedWindow::Shelf {
                sort,
                offset,
                limit,
                ..
            } => {
                crate::shelves::order_shelf(&mut shelf.items, *sort);
                stored.shelf_order = Some(shelf_order_digest(stored.computed_at, &shelf.items));
                let end = offset.saturating_add(*limit).min(shelf.items.len());
                let start = (*offset).min(end);
                shelf.items = shelf.items.drain(start..end).collect();
            }
        }
    }
    if !join_first {
        pool = join_stored_feed(library, subject, &mut stored.feed, PoolRead::CardsOnly).await?;
    }
    crate::availability::join_branch_availability(library, &mut stored.feed, pool.as_ref()).await?;
    Ok(Some(stored))
}

/// Digests a See all shelf's order: the ranking time, then each title's
/// work key, in order.
///
/// # Returns
///
/// The first 16 bytes of the SHA-256, as lowercase hex.
fn shelf_order_digest(
    computed_at: DateTime<Utc>,
    items: &[crate::recommend::Recommendation],
) -> String {
    let mut hash = Sha256::new();
    hash.update(computed_at.to_rfc3339().as_bytes());
    for item in items {
        hash.update([0u8]);
        hash.update(item.work_key.as_bytes());
    }
    hash.finalize()[..16]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// How much of a subject's candidate pool [`join_stored_feed`] reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PoolRead {
    /// Every candidate: the feed is filtered or sorted after the join.
    Whole,
    /// Only the rows of the products `feed`'s cards name: the feed is
    /// already cut to what is returned. A first page carries a fraction of
    /// the pool, and the pool's rows are the largest part of the read.
    CardsOnly,
}

/// Joins the pool metadata onto every card of `feed`, when any card needs
/// it.
///
/// # Arguments
///
/// * `library` - Library store.
/// * `subject` - Whose pool to read.
/// * `feed` - The feed whose cards get the metadata.
/// * `read` - Whether to read the whole pool or only `feed`'s cards' rows.
///
/// # Returns
///
/// The pool read, or `None` when no card names a storefront edition.
///
/// # Errors
///
/// Returns the library read error.
async fn join_stored_feed(
    library: &LibraryStore,
    subject: &DiscoverSubject,
    feed: &mut DiscoverFeed,
    read: PoolRead,
) -> Result<Option<CandidatePool>> {
    if !feed_needs_pool(feed) {
        return Ok(None);
    }
    let rows = match read {
        PoolRead::Whole => library.list_discover_candidates(subject).await?,
        PoolRead::CardsOnly => {
            let products: Vec<String> = feed
                .shelves
                .iter()
                .flat_map(|shelf| &shelf.items)
                .flat_map(CandidatePool::edition_keys)
                .map(|(_, product)| product.to_owned())
                .collect();
            library
                .list_discover_candidates_for_products(subject, &products)
                .await?
        }
    };
    let pool = CandidatePool::from_rows(&rows);
    join_feed(feed, &pool);
    Ok(Some(pool))
}

/// Drops each shelf of `feed` whose heading is named only from works
/// `scope` now hides.
///
/// A stored feed is withheld when the scope itself changed
/// ([`FeedStanding::Withheld`]), and its cards are checked against the
/// scope on every read. A catalog change (a tag, genre or explicit flag on
/// a work) can still put the works a heading is named from outside a
/// scope that did not change: "Because you wishlisted {Title}" or "More
/// from {Author}" would then name what the patron may not see until the
/// next ranking. Each shelf records those works
/// ([`crate::shelves::DiscoverShelf::seeds`]), and a shelf goes when the
/// library holds every one of them and the scope hides them all. A work
/// the library does not hold (a wish for a book nobody has) has no row
/// for the scope to judge and keeps its shelf, as it keeps its place in
/// the taste.
///
/// # Arguments
///
/// * `library` - Library store.
/// * `feed` - The feed read for a scoped patron.
/// * `scope` - What the patron may see.
///
/// # Errors
///
/// Returns the library read error; the caller then shows no feed.
pub async fn drop_hidden_seed_shelves(
    library: &LibraryStore,
    feed: &mut DiscoverFeed,
    scope: &bookclerk_library::WorkScope,
) -> Result<()> {
    let ids: Vec<String> = feed
        .shelves
        .iter()
        .flat_map(|shelf| shelf.seeds.iter().cloned())
        .collect::<std::collections::BTreeSet<String>>()
        .into_iter()
        .collect();
    if ids.is_empty() {
        return Ok(());
    }
    let hidden: Vec<String> = library
        .works_hidden_by(scope, ids)
        .await?
        .into_iter()
        .collect();
    if hidden.is_empty() {
        return Ok(());
    }
    let gone = library.held_works(&hidden).await?;
    feed.shelves
        .retain(|shelf| shelf.seeds.is_empty() || !shelf.seeds.iter().all(|w| gone.contains(w)));
    Ok(())
}

/// Reads one subject's stored feed without joining its catalog metadata,
/// for callers that need only whether it exists and when it was ranked.
///
/// The cards come back as stored: references and the subject's own fields,
/// without the description, cover and other metadata
/// [`stored_subject_feed`] joins from the candidate pool. Hidden shelves
/// are kept. No candidate row is read.
///
/// # Returns
///
/// `None` when the subject has no stored feed yet, or it does not decode.
///
/// # Errors
///
/// Returns the library read error.
pub async fn stored_subject_feed_state(
    library: &LibraryStore,
    subject: &DiscoverSubject,
) -> Result<Option<StoredSubjectFeed>> {
    Ok(library
        .get_discover_feed(subject)
        .await?
        .and_then(|stored| subject_feed_of(subject, stored)))
}

/// `stored` decoded for `subject`; `None` when it does not decode.
fn subject_feed_of(
    subject: &DiscoverSubject,
    stored: bookclerk_library::StoredFeed,
) -> Option<StoredSubjectFeed> {
    let Some(DecodedFeed { feed, scored }) = decode_stored_feed(&stored.feed_json) else {
        tracing::debug!(subject = %subject.key(), "stored discover feed does not decode");
        return None;
    };
    Some(StoredSubjectFeed {
        feed,
        scored,
        scope: stored.seed_scope,
        computed_at: stored.computed_at,
        candidates_fetched_at: stored.candidates_fetched_at,
        shelf_order: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_seed_is_as_old_as_the_number_of_newer_signals() {
        let at = |minutes: i64| {
            DateTime::<Utc>::from_timestamp(1_800_000_000 + minutes * 60, 0).expect("a time")
        };
        let wishes: Vec<String> = ["w-old", "w-new", "w-tie-a", "w-tie-b", "w-undated"]
            .iter()
            .map(|w| (*w).to_string())
            .collect();
        let wished_at: HashMap<String, DateTime<Utc>> = [
            ("w-old", at(0)),
            ("w-new", at(30)),
            ("w-tie-a", at(20)),
            ("w-tie-b", at(20)),
            // A time of a work that is no seed is not read.
            ("not-a-seed", at(99)),
        ]
        .into_iter()
        .map(|(work, time)| (work.to_string(), time))
        .collect();
        let taste = SubjectTaste::household(
            Vec::new(),
            Vec::new(),
            wishes,
            wished_at,
            HashSet::new(),
            OwnedIdentities::default(),
        );
        let seeds = profile_seeds(&DiscoverSubject::Operator, &taste);
        let age = |work: &str| seeds[work].age;
        assert_eq!(age("w-new"), 0);
        assert_eq!(age("w-tie-a"), 1);
        assert_eq!(age("w-tie-b"), 1, "works of one moment share a place");
        assert_eq!(age("w-old"), 3);
        assert_eq!(age("w-undated"), 4, "a work with no date is oldest");
        assert!(!seeds.contains_key("not-a-seed"));
        // When each work first showed up is the same while each has one
        // signal.
        for work in ["w-new", "w-tie-a", "w-old", "w-undated"] {
            assert_eq!(seeds[work].first_age, seeds[work].age, "{work}");
        }
    }

    /// Listening to an old wish again makes it the newest signal, while
    /// it first showed up before the others.
    #[test]
    fn a_relisten_is_new_but_the_work_arrived_long_ago() {
        let at = |minutes: i64| {
            DateTime::<Utc>::from_timestamp(1_800_000_000 + minutes * 60, 0).expect("a time")
        };
        let wishes: Vec<String> = ["w-old", "w-new"]
            .iter()
            .map(|w| (*w).to_string())
            .collect();
        let wished_at: HashMap<String, DateTime<Utc>> = [("w-old", at(0)), ("w-new", at(30))]
            .into_iter()
            .map(|(work, time)| (work.to_string(), time))
            .collect();
        let listening = vec![ListeningSignal {
            identity_id: None,
            provider: "local".into(),
            external_user_id: "u".into(),
            work_id: Some("w-old".into()),
            authors: None,
            progress: Some(0.5),
            current_time_seconds: None,
            duration_seconds: None,
            is_finished: false,
            last_listened_at: Some(at(60)),
        }];
        let taste = SubjectTaste::household(
            Vec::new(),
            listening,
            wishes,
            wished_at,
            HashSet::new(),
            OwnedIdentities::default(),
        );
        let seeds = profile_seeds(&DiscoverSubject::Operator, &taste);
        assert_eq!(seeds["w-old"].age, 0, "the relisten is the newest signal");
        assert_eq!(seeds["w-old"].first_age, 1, "it arrived first");
        assert_eq!(seeds["w-new"].age, 1);
        assert_eq!(seeds["w-new"].first_age, 0);
    }

    /// A queue entry for one recording of `work`, holding the wish `uuid`.
    fn track_entry(work: &str, kind: &str, uuid: &str) -> GlobalQueueEntry {
        GlobalQueueEntry {
            edition_id: None,
            expression_id: Some(format!("x-{kind}")),
            work_key: format!("soft:{work}"),
            own_track_only: false,
            work_id: work.into(),
            recording: bookclerk_library::RecordingTrack::of_expression(
                kind,
                "unabridged",
                Some("en"),
            ),
            title: work.into(),
            authors: None,
            asin: None,
            isbn: None,
            cover_url: None,
            description: None,
            subtitle: None,
            narrators: None,
            series: None,
            series_index: None,
            publisher: None,
            length_minutes: None,
            published_at: None,
            genres: None,
            language: None,
            store_editions: Vec::new(),
            purchase_hints: Vec::new(),
            wish_count: 1,
            wishers: Vec::new(),
            sample_uuids: vec![uuid.into()],
            first_requested_at: Utc::now(),
            last_requested_at: Utc::now(),
        }
    }

    /// The stored feed's wish check, for a card showing the dramatisation
    /// with the abridged narration's wish folded in and the unabridged
    /// narration already held: the held sibling keeps the feed current,
    /// and holding either the shown or the folded recording makes it stale.
    #[test]
    fn a_stored_feed_is_stale_once_a_shown_or_folded_wish_is_held() {
        let mut abridged = track_entry("w", "narration", "wish-a");
        abridged.recording =
            bookclerk_library::RecordingTrack::of_expression("narration", "abridged", Some("en"));
        let narrated = track_entry("w", "narration", "wish-n");
        let dramatised = track_entry("w", "dramatisation", "wish-d");
        let queue = vec![narrated.clone(), dramatised.clone(), abridged.clone()];
        let card = crate::recommend::Recommendation {
            work_id: Some("w".into()),
            from_request: true,
            request_uuid: Some("wish-d".into()),
            folded_request_uuids: vec!["wish-a".into()],
            ..crate::recommend::Recommendation::default()
        };
        let card: crate::recommend::Recommendation =
            serde_json::from_str(&serde_json::to_string(&card).unwrap()).unwrap();
        let shown = shown_queue_entries([&card], queue);
        let held = |entries: &[&GlobalQueueEntry]| -> std::collections::BTreeSet<String> {
            entries.iter().map(|e| e.entry_key()).collect()
        };
        assert!(!shown_wish_satisfied(&shown, &held(&[&narrated])));
        assert!(shown_wish_satisfied(
            &shown,
            &held(&[&narrated, &dramatised])
        ));
        assert!(shown_wish_satisfied(&shown, &held(&[&narrated, &abridged])));
    }

    #[test]
    fn a_stored_wish_card_names_only_its_own_entry() {
        let queue = vec![
            track_entry("w", "narration", "wish-n"),
            track_entry("w", "dramatisation", "wish-d"),
        ];
        // The card as a stored feed reads it back: no recording, no
        // expression, only the wish it came from.
        let card = crate::recommend::Recommendation {
            work_id: Some("w".into()),
            expression_id: Some("x-dramatisation".into()),
            from_request: true,
            request_uuid: Some("wish-d".into()),
            ..crate::recommend::Recommendation::default()
        };
        let stored: crate::recommend::Recommendation =
            serde_json::from_str(&serde_json::to_string(&card).unwrap()).unwrap();
        assert_eq!(stored.expression_id, None);
        let shown = shown_queue_entries([&stored], queue.clone());
        assert_eq!(shown.len(), 1);
        assert_eq!(
            shown[0].recording.as_ref().map(|t| t.kind),
            Some(bookclerk_library::RecordingKind::Dramatisation)
        );
        // An older card without its wish names every entry of its work.
        let older = crate::recommend::Recommendation {
            request_uuid: None,
            ..stored.clone()
        };
        assert_eq!(shown_queue_entries([&older], queue.clone()).len(), 2);
        // A store card names none.
        let store_card = crate::recommend::Recommendation {
            work_id: Some("w".into()),
            ..crate::recommend::Recommendation::default()
        };
        assert!(shown_queue_entries([&store_card], queue.clone()).is_empty());
        // A card that took in the other recording's wish names both
        // entries, so that wish's acquisition makes the feed stale too.
        let folded = crate::recommend::Recommendation {
            folded_request_uuids: vec!["wish-n".into()],
            ..stored.clone()
        };
        let folded: crate::recommend::Recommendation =
            serde_json::from_str(&serde_json::to_string(&folded).unwrap()).unwrap();
        assert_eq!(shown_queue_entries([&folded], queue).len(), 2);
    }

    #[test]
    fn seeds_alternate_books_and_wishes() {
        let seed = |t: &str| SeedTitle::from_wish(t, None, None, None);
        let titles =
            |v: Vec<SeedTitle>| -> Vec<String> { v.into_iter().map(|s| s.seed.title).collect() };
        assert_eq!(
            titles(interleave_seeds(
                vec![seed("b1"), seed("b2"), seed("b3")],
                vec![seed("w1")]
            )),
            vec!["b1", "w1", "b2", "b3"]
        );
        assert_eq!(
            titles(interleave_seeds(Vec::new(), vec![seed("w1"), seed("w2")])),
            vec!["w1", "w2"]
        );
    }

    /// A seed titled `title` with `categories`.
    fn seed_with(title: &str, categories: Option<&str>) -> SeedTitle {
        SeedTitle {
            seed: bookclerk_source::ExpandSeed {
                source: "libro".into(),
                product_id: title.into(),
                title: title.into(),
                authors: None,
                narrators: None,
                series: None,
                series_asin: None,
                asin: None,
                isbn: None,
                region: "us".into(),
            },
            wished: None,
            categories: categories.map(str::to_string),
        }
    }

    #[test]
    fn taste_genres_are_vocabulary_genres_most_seeds_carry() {
        let seeds = [
            seed_with(
                "Neuromancer",
                Some("Science Fiction & Fantasy > Science Fiction > Cyberpunk"),
            ),
            seed_with("Dune", Some("Science Fiction, Space Opera, Fiction")),
            seed_with("Hyperion", Some("science fiction > Space Opera")),
            seed_with("Untagged", None),
            seed_with(
                "Snow Crash",
                Some(
                    "Science Fiction & Fantasy > Science Fiction > Cyberpunk; \
                     Science Fiction & Fantasy > Fantasy > Paranormal & Urban",
                ),
            ),
            seed_with("Emma", Some("Romance; Classics")),
            seed_with("Persuasion", Some("Classics, Romance, Audiobooks")),
        ];
        // Space Opera and Cyberpunk are each carried by two seeds and speak
        // for their root, Science Fiction (Space Opera's seeds are the
        // stronger pair); Romance (a root with no kept child) follows. A
        // genre one seed names (from Audible's "Paranormal & Urban")
        // steers nothing.
        let genres = taste_genres(&seeds);
        assert_eq!(genres, ["Space Opera", "Cyberpunk", "Romance"]);
        assert!(taste_genres(&[seed_with("Untagged", None)]).is_empty());
    }

    #[test]
    fn a_taste_genre_needs_a_share_of_the_tagged_seeds() {
        // Twenty fantasy seeds and two that name paranormal: two is under a
        // tenth of twenty-two, so only the fantasy genre is browsed.
        let mut seeds: Vec<SeedTitle> = (0..20)
            .map(|n| seed_with(&format!("Epic {n}"), Some("Fantasy > Epic")))
            .collect();
        seeds.push(seed_with("Shifter", Some("Fantasy > Paranormal")));
        seeds.push(seed_with("Witch", Some("Fantasy > Paranormal")));
        assert_eq!(taste_genres(&seeds), ["Epic Fantasy"]);
        // The strongest seeds weigh most: with the same counts, the genre
        // the first seeds carry leads.
        let close = [
            seed_with("a", Some("Fantasy > Epic")),
            seed_with("b", Some("Fantasy > Epic")),
            seed_with("c", Some("Science Fiction > Cyberpunk")),
            seed_with("d", Some("Science Fiction > Cyberpunk")),
        ];
        assert_eq!(taste_genres(&close), ["Epic Fantasy", "Cyberpunk"]);
        assert!(seed_fit(0) > seed_fit(8));
    }

    #[test]
    fn a_store_is_asked_a_taste_genre_after_every_second_seed() {
        let seeds: Vec<SeedTitle> = ["a", "b", "c", "d", "e"]
            .iter()
            .map(|title| seed_with(title, None))
            .collect();
        let taste = vec![String::from("Fantasy"), String::from("Horror")];
        let starter = vec![String::from("fantasy"), String::from("Romance")];
        let asks: Vec<String> = planned_asks(&seeds, &taste, &starter)
            .into_iter()
            .map(|ask| match ask {
                Ask::Seed(seed) => seed.seed.title.clone(),
                Ask::Genre(genre) => format!("genre {genre}"),
            })
            .collect();
        // The starter genre the taste already names is not asked twice.
        assert_eq!(
            asks,
            [
                "a",
                "b",
                "genre Fantasy",
                "c",
                "d",
                "genre Horror",
                "e",
                "genre Romance"
            ]
        );
        // With fewer seeds than genres, the genres left follow the seeds.
        let asks = planned_asks(&seeds[..1], &taste, &[]);
        assert_eq!(asks.len(), 3);
        assert!(matches!(asks[0], Ask::Seed(_)));
        assert!(matches!(asks[2], Ask::Genre("Horror")));
    }

    #[test]
    fn call_keys_separate_their_parts() {
        assert_ne!(
            call_key("a", "expand", &["bc"]),
            call_key("a", "expand", &["b", "c"])
        );
        assert_ne!(
            call_key("audible", "deals", &[]),
            call_key("chirp", "deals", &[])
        );
        assert_eq!(call_key("a", "k", &["x"]), call_key("a", "k", &["x"]));
        assert_eq!(call_key("a", "k", &[]).len(), 64);
    }

    /// A storefront double: deals answer from `deals`, or every call fails.
    struct FakeStore {
        /// Store id.
        id: &'static str,
        /// Plugin instance id, for a store that runs as an instance.
        instance: Option<&'static str>,
        /// Product ids `list_deals` returns; `None` makes every call fail.
        deals: Option<Vec<&'static str>>,
        /// Calls made to the store (cached answers do not count).
        calls: std::sync::Arc<std::sync::atomic::AtomicUsize>,
        /// Price lookups made to the store.
        price_calls: std::sync::Arc<std::sync::atomic::AtomicUsize>,
        /// Whether it answers related lists (`relatedListing`).
        related: bool,
    }

    #[async_trait::async_trait]
    impl ContentSource for FakeStore {
        fn id(&self) -> &str {
            self.id
        }

        fn plugin_instance_id(&self) -> Option<&str> {
            self.instance
        }

        fn portal_auth_mode(&self) -> bookclerk_source::PortalAuthMode {
            bookclerk_source::PortalAuthMode::Password
        }

        fn portal_brand(&self) -> bookclerk_source::SourceBrand {
            bookclerk_source::SourceBrand {
                id: "fake",
                name: "Fake",
                bg: "#000000",
                fg: "#ffffff",
                accent: "#000000",
                icon_url: "",
            }
        }

        async fn login(
            &self,
            _scope: &bookclerk_library::SourceScope,
            _opts: bookclerk_source::LoginOptions,
        ) -> bookclerk_source::Result<bookclerk_source::SourceAccount> {
            Err(bookclerk_source::SourceError::api("unused"))
        }

        async fn list_accounts(
            &self,
            _scope: &bookclerk_library::SourceScope,
        ) -> bookclerk_source::Result<Vec<bookclerk_source::SourceAccount>> {
            Ok(Vec::new())
        }

        async fn scan(
            &self,
            _scope: &bookclerk_library::SourceScope,
            _opts: bookclerk_source::ScanOptions,
        ) -> bookclerk_source::Result<bookclerk_source::ScanSummary> {
            Ok(bookclerk_source::ScanSummary::default())
        }

        async fn fetch_title(
            &self,
            _scope: &bookclerk_library::SourceScope,
            _account_id: &str,
            _title_id: &str,
            _opts: &bookclerk_source::FetchOptions,
        ) -> bookclerk_source::Result<bookclerk_source::SourceFetch> {
            Err(bookclerk_source::SourceError::api("unused"))
        }

        fn answers_related_listing(&self) -> bool {
            self.related
        }

        async fn list_deals(&self, _limit: usize) -> bookclerk_source::Result<Vec<CatalogHit>> {
            self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let Some(deals) = &self.deals else {
                return Err(bookclerk_source::SourceError::api("store is down"));
            };
            Ok(deals
                .iter()
                .map(|id| CatalogHit {
                    product_id: (*id).to_string(),
                    title: format!("Deal {id}"),
                    origin: String::from("deals"),
                    cover_url: Some(format!("https://covers.example/{id}.jpg")),
                    description: Some(format!("The long blurb of deal {id}. ").repeat(20)),
                    work_kind: bookclerk_source::records::WorkKind::Book,
                    expression_kind: bookclerk_source::records::ExpressionKind::Narration,
                    media_kind: bookclerk_source::records::MediaKind::Audio,
                    ..CatalogHit::default()
                })
                .collect())
        }

        async fn expand_candidates(
            &self,
            seed: &bookclerk_source::ExpandSeed,
            _limit: usize,
        ) -> bookclerk_source::Result<Vec<CatalogHit>> {
            self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if self.deals.is_none() {
                return Err(bookclerk_source::SourceError::api("store is down"));
            }
            Ok(vec![CatalogHit {
                product_id: format!("near-{}", seed.product_id),
                title: format!("Near {}", seed.title),
                origin: String::from("related"),
                work_kind: bookclerk_source::records::WorkKind::Book,
                expression_kind: bookclerk_source::records::ExpressionKind::Narration,
                media_kind: bookclerk_source::records::MediaKind::Audio,
                ..CatalogHit::default()
            }])
        }

        /// Every product costs 12.34 at this store.
        async fn purchase_hint(
            &self,
            opts: &PurchaseHintOpts,
        ) -> bookclerk_source::Result<Option<bookclerk_source::SourcePurchaseHint>> {
            self.price_calls
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if self.id == "limited" {
                return Err(SourceError::RateLimited(Some(Duration::from_secs(60))));
            }
            Ok(opts
                .product_id
                .clone()
                .map(|product_id| bookclerk_source::SourcePurchaseHint {
                    product_id,
                    title: opts.title.clone(),
                    url: None,
                    price_cents: Some(1_234),
                    currency: Some(String::from("USD")),
                    price_label: Some(String::from("$12.34")),
                    ..Default::default()
                }))
        }
    }

    /// A library with two members' books: Alice's account is linked to her
    /// identity, Bob's is not linked to anyone.
    async fn two_member_library() -> (LibraryStore, bookclerk_library::PortalIdentity) {
        let library = bookclerk_db_testkit_store::sqlite::open_store_memory()
            .await
            .unwrap();
        for (account, product, title) in [
            ("alice@example.com", "a1", "Alice Book"),
            ("bob@example.com", "b1", "Bob Book"),
        ] {
            library
                .upsert_account("libro", account, "us", None, true, "libro")
                .await
                .unwrap();
            let mut book = bookclerk_library::NewBook::minimal(product, account, "us", title);
            book.source = "libro".into();
            book.plugin_key = "libro".into();
            book.asin = None;
            book.isbn = Some(format!("97800000000{}", &product[1..]));
            book.authors = Some("Ann Author".into());
            library.upsert_book(&book).await.unwrap();
        }
        let alice = library
            .upsert_portal_identity("oidc", "alice", Some("Alice"))
            .await
            .unwrap();
        library
            .link_account(alice.id, "libro", "alice@example.com", "libro")
            .await
            .unwrap();
        (library, alice)
    }

    #[test]
    fn the_interests_of_a_taste_take_turns_as_seeds() {
        use crate::taste_profile::{Evidence, ProfileMember, SemanticProfile};
        let space = bookclerk_library::VectorSpace {
            model: "@embedder/topics".into(),
            revision: "r1".into(),
            packs: String::new(),
        };
        let mut profile = SemanticProfile::measured(
            &space,
            &[
                (&[1.0, 0.0, 0.0], 1.0, 0.0, 1.0),
                (&[0.0, 1.0, 0.0], 1.0, 0.0, 1.0),
            ],
        );
        let members = |ids: &[&str]| -> Vec<ProfileMember> {
            ids.iter()
                .map(|id| ProfileMember {
                    work_id: (*id).into(),
                    weight: 1.0,
                    evidence: vec![Evidence::Held],
                    also: Vec::new(),
                    built_with: None,
                })
                .collect()
        };
        profile.axes[0].members = members(&["d1", "d2", "d3"]);
        profile.axes[1].members = members(&["s1"]);
        // Best first, the three dragons ahead of everything else.
        let books = vec!["d1", "d2", "d3", "loose", "s1"];
        fn work<'a>(book: &'a &str) -> &'a str {
            book
        }
        assert_eq!(
            by_interest(books.clone(), work, &profile),
            ["d1", "s1", "loose", "d2", "d3"]
        );
        // One axis, or none: the order stays.
        profile.axes.truncate(1);
        assert_eq!(by_interest(books.clone(), work, &profile), books);
    }

    #[tokio::test]
    async fn a_member_reads_a_shared_book_by_their_own_purchase() {
        let library = bookclerk_db_testkit_store::sqlite::open_store_memory()
            .await
            .unwrap();
        for (account, product, bought) in [
            ("alice@example.com", "a1", "2020-01-01T00:00:00Z"),
            ("bob@example.com", "b1", "2026-01-01T00:00:00Z"),
        ] {
            library
                .upsert_account("libro", account, "us", None, true, "libro")
                .await
                .unwrap();
            let mut book =
                bookclerk_library::NewBook::minimal(product, account, "us", "Shared Book");
            book.source = "libro".into();
            book.plugin_key = "libro".into();
            book.asin = None;
            book.isbn = Some("9780000000011".into());
            book.authors = Some("Ann Author".into());
            book.purchased_at = Some(bought.parse().unwrap());
            // Bob's copy is the full-cast production.
            book.narrators = (product == "b1").then(|| "A Full Cast".into());
            library.upsert_book(&book).await.unwrap();
        }
        let alice = library
            .upsert_portal_identity("oidc", "alice", Some("Alice"))
            .await
            .unwrap();
        library
            .link_account(alice.id, "libro", "alice@example.com", "libro")
            .await
            .unwrap();
        let household = library.taste_titles().await.unwrap();
        assert_eq!(household.len(), 1, "one work on both accounts");
        let bob_bought = Some("2026-01-01T00:00:00Z".parse().unwrap());
        assert_eq!(household[0].purchased_at, bob_bought);

        let opts = RecommendOptions::default();
        let user = alice.user_id.unwrap();
        let own = load_subject_taste(&library, &DiscoverSubject::User(user), &opts)
            .await
            .unwrap();
        let shared = own
            .books
            .iter()
            .find(|book| book.work_id == household[0].work_id)
            .unwrap();
        // Bob's newer purchase does not make it recent for Alice.
        assert_eq!(
            shared.purchased_at,
            Some("2020-01-01T00:00:00Z".parse().unwrap())
        );
        // Nor does his dramatisation count as her choice.
        assert!(shared.dramatised.is_none() && shared.narrated.is_some());
        // The household's taste dates it by anyone's purchase.
        let operator = load_subject_taste(&library, &DiscoverSubject::Operator, &opts)
            .await
            .unwrap();
        assert_eq!(operator.books[0].purchased_at, bob_bought);
        assert!(operator.books[0].dramatised.is_some() && operator.books[0].narrated.is_some());
    }

    #[tokio::test]
    async fn a_book_held_in_another_of_their_libraries_is_their_own() {
        use bookclerk_library::entities::person_held_works;
        use sea_orm::{ActiveModelTrait, Set};
        let (library, alice) = two_member_library().await;
        let opts = RecommendOptions::default();
        let user = alice.user_id.unwrap();
        let household = library.taste_titles().await.unwrap();
        let bob_book = household
            .iter()
            .find(|book| book.title == "Bob Book")
            .unwrap();
        // What another of her libraries said she holds there.
        person_held_works::ActiveModel {
            user_id: Set(user),
            work_id: Set(bob_book.work_id.clone()),
            created_at: Set("2026-12-13T00:00:00Z".into()),
        }
        .insert(library.db())
        .await
        .unwrap();
        let own = load_subject_taste(&library, &DiscoverSubject::User(user), &opts)
            .await
            .unwrap();
        // Both books are hers now: none blends in from the household.
        let titles: HashSet<&str> = own.books.iter().map(|b| b.title.as_str()).collect();
        assert_eq!(titles, HashSet::from(["Alice Book", "Bob Book"]));
        assert!(own.weights.is_empty(), "{:?}", own.weights);
        // Bob's purchase does not date it for her.
        let held = own.books.iter().find(|b| b.title == "Bob Book").unwrap();
        assert_eq!(held.purchased_at, None);
    }

    #[tokio::test]
    async fn a_member_seeds_from_their_own_books_and_others_from_the_household() {
        let (library, alice) = two_member_library().await;
        let opts = RecommendOptions::default();
        let user = alice.user_id.unwrap();

        let own = load_subject_taste(&library, &DiscoverSubject::User(user), &opts)
            .await
            .unwrap();
        assert_eq!(own.scope, SeedScope::Own);
        // Her one book is too little on its own, so Bob's blends in behind
        // it at half weight.
        let titles: Vec<&str> = own.books.iter().map(|b| b.title.as_str()).collect();
        assert_eq!(titles, vec!["Alice Book", "Bob Book"]);
        assert!(!own.weights.contains_key(&own.books[0].work_id));
        assert_eq!(
            own.weights.get(&own.books[1].work_id),
            Some(&HOUSEHOLD_BLEND_WEIGHT)
        );
        assert_eq!(own.linked_sources, HashSet::from([String::from("libro")]));
        let seeds: Vec<String> = own
            .book_seeds(8, "us", None)
            .into_iter()
            .map(|s| s.seed.title)
            .collect();
        assert_eq!(
            seeds,
            vec!["Alice Book", "Bob Book"],
            "own books seed first"
        );

        let portal = load_subject_taste(&library, &DiscoverSubject::Portal(alice.id), &opts)
            .await
            .unwrap();
        assert_eq!(portal.scope, SeedScope::Own);
        assert_eq!(portal.books.len(), 2);

        let operator = load_subject_taste(&library, &DiscoverSubject::Operator, &opts)
            .await
            .unwrap();
        assert_eq!(operator.scope, SeedScope::Household);
        assert_eq!(operator.books.len(), 2);
        assert!(operator.weights.is_empty());

        // An identity with nothing linked, and a user with no identity, fall
        // back to the household.
        let carol = library
            .upsert_portal_identity("oidc", "carol", Some("Carol"))
            .await
            .unwrap();
        for subject in [
            DiscoverSubject::Portal(carol.id),
            DiscoverSubject::User(9_999),
        ] {
            let taste = load_subject_taste(&library, &subject, &opts).await.unwrap();
            assert_eq!(taste.scope, SeedScope::Household, "{subject:?}");
            assert_eq!(taste.books.len(), 2);
        }
    }

    /// The library's books count for less with each book of the member's
    /// own, and not at all once those are enough.
    #[test]
    fn the_librarys_share_declines_with_a_members_own_books() {
        let weights: Vec<f64> = (0..=OWN_TASTE_THRESHOLD)
            .map(household_blend_weight)
            .collect();
        assert_eq!(weights, [0.5, 0.5, 0.375, 0.25, 0.125, 0.0]);
        assert_eq!(household_blend_weight(40), 0.0);
    }

    /// However many books the library has, together they count no more
    /// than a fixed prior beside a member's own.
    #[test]
    fn a_large_library_counts_each_book_for_less() {
        // Up to sixteen books only held (half a point each, eight in
        // all): the blend weight itself.
        assert_eq!(household_book_weight(1, 1.0), 0.5);
        assert_eq!(household_book_weight(1, 8.0), 0.5);
        assert_eq!(household_book_weight(1, 0.0), 0.5);
        // Four hundred held books, or forty finished and rated ones:
        // the same four points in all.
        for mass in [200.0, 40.0 * 5.5] {
            let each = household_book_weight(1, mass);
            assert!((each * mass - HOUSEHOLD_PRIOR_MASS).abs() < 1e-9);
            // The prior shrinks with what is known of the member.
            let later = household_book_weight(3, mass);
            assert!((later * mass - HOUSEHOLD_PRIOR_MASS / 2.0).abs() < 1e-9);
            assert_eq!(household_book_weight(5, mass), 0.0);
        }
    }

    /// The bound holds on the weights the profile is built from: a large
    /// household that finished and rated every book weighs no more in a
    /// member's taste than the prior, beside the member's few wishes.
    #[tokio::test]
    async fn a_large_household_stays_within_the_prior_beside_a_few_wishes() {
        use crate::taste_profile::Evidence;
        let library = bookclerk_db_testkit_store::sqlite::open_store_memory()
            .await
            .unwrap();
        library
            .upsert_account("libro", "home@example.com", "us", None, true, "libro")
            .await
            .unwrap();
        let ben = library
            .create_user(bookclerk_library::UserRole::Member, Some("Ben"), None)
            .await
            .unwrap();
        let household = 60_usize;
        for at in 0..household {
            let mut book = bookclerk_library::NewBook::minimal(
                format!("h{at}"),
                "home@example.com",
                "us",
                format!("Household Book {at}"),
            );
            book.source = "libro".into();
            book.plugin_key = "libro".into();
            book.asin = None;
            book.isbn = Some(format!("97811111{at:05}"));
            book.authors = Some(format!("Author {at}"));
            let stored = library.upsert_book(&book).await.unwrap();
            let work = work_of(&library, &stored.holding_id).await;
            library
                .set_user_title_state(
                    ben.id,
                    &work,
                    &bookclerk_library::UserBookFields {
                        is_finished: Some(true),
                        rating_overall: Some(5.0),
                        ..Default::default()
                    },
                )
                .await
                .unwrap();
        }
        let carol = library
            .upsert_portal_identity("oidc", "carol", Some("Carol"))
            .await
            .unwrap();
        let subject = DiscoverSubject::Portal(carol.id);
        let masses = |taste: &SubjectTaste| {
            let seeds = profile_seeds(&subject, taste);
            let of = |kind: Evidence| -> f64 {
                seeds
                    .values()
                    .filter(|seed| seed.evidence.contains(&kind))
                    .map(|seed| seed.weight)
                    .sum()
            };
            (of(Evidence::Household), of(Evidence::Wished))
        };
        for wishes in 1..=3_usize {
            wish_of(
                &library,
                carol.id,
                &format!("Carol's Wish {wishes}"),
                &format!("97822222222{wishes:02}"),
            )
            .await;
            let taste = load_subject_taste(&library, &subject, &RecommendOptions::default())
                .await
                .unwrap();
            assert_eq!(taste.scope, SeedScope::Own);
            assert_eq!(taste.books.len(), household, "every book blends in");
            let known = taste.wish_work_ids.len();
            let prior =
                HOUSEHOLD_PRIOR_MASS * household_blend_weight(known) / HOUSEHOLD_BLEND_WEIGHT;
            let (library_mass, wished) = masses(&taste);
            assert!(
                (library_mass - prior).abs() < 1e-6,
                "{wishes} wishes: the library weighs {library_mass}, the prior is {prior}"
            );
            // By count alone it weighed 5.5 times the prior: every book
            // is finished and rated five stars.
            assert!(library_mass < 0.2 * 5.5 * prior + 1e-6);
            let each = crate::taste_axes::WISH_SEED_WEIGHT;
            let wished_works = f64::from(u32::try_from(known).unwrap());
            assert!((wished - each * wished_works).abs() < 1e-9);
        }
    }

    /// A work a patron's scope hides is no part of their taste, on the
    /// library's fallback and when it blends in, and another patron's wish
    /// is never theirs.
    #[tokio::test]
    async fn hidden_works_and_other_patrons_wishes_shape_no_taste() {
        use bookclerk_control_plane::{
            set_patron_scope, PatronScope, RuleEffect, ScopeField, ScopeRule,
        };
        let (library, alice) = two_member_library().await;
        let opts = RecommendOptions::default();
        // A third book, of a kind one patron may not see.
        library
            .upsert_account("libro", "cy@example.com", "us", None, true, "libro")
            .await
            .unwrap();
        let mut book =
            bookclerk_library::NewBook::minimal("c1", "cy@example.com", "us", "Grim Book");
        book.source = "libro".into();
        book.plugin_key = "libro".into();
        book.asin = None;
        book.isbn = Some("9780000000003".into());
        book.categories = Some("Horror".into());
        library.upsert_book(&book).await.unwrap();
        // Carol wishes for a work.
        let carol = library
            .upsert_portal_identity("oidc", "carol", Some("Carol"))
            .await
            .unwrap();
        library
            .create_title_request(&bookclerk_library::NewTitleRequest {
                uuid: None,
                identity_id: Some(carol.id),
                title: "Hail Mary".into(),
                authors: Some("Andy Weir".into()),
                asin: None,
                isbn: None,
                notes: None,
                status: RequestStatus::Open,
                resolved_edition_id: None,
                cover_url: None,
            })
            .await
            .unwrap();
        let no_horror = || {
            Some(PatronScope {
                rules: vec![ScopeRule {
                    field: ScopeField::Genre,
                    value: "Horror".into(),
                    effect: RuleEffect::Exclude,
                }],
                explicit: Default::default(),
            })
        };

        // The operator's taste is the library's: every book, every wish.
        let operator = load_subject_taste(&library, &DiscoverSubject::Operator, &opts)
            .await
            .unwrap();
        assert_eq!(operator.books.len(), 3);
        assert_eq!(operator.wish_work_ids.len(), 1);
        // A scope is read against the library's page index.
        let works: Vec<String> = operator.books.iter().map(|b| b.work_id.clone()).collect();
        library.refresh_library_works(&works).await.unwrap();

        // A local patron with nothing of their own stands on the library's
        // books: not the hidden one, and not Carol's wish.
        let kid = library
            .create_user(bookclerk_library::UserRole::Member, Some("Kit"), None)
            .await
            .unwrap();
        let subject = DiscoverSubject::User(kid.id);
        let open = load_subject_taste(&library, &subject, &opts).await.unwrap();
        assert_eq!(open.books.len(), 3, "nothing is hidden yet");
        assert!(open.wish_work_ids.is_empty(), "Carol's wish is hers");
        set_patron_scope(&library, kid.id, no_horror())
            .await
            .unwrap();
        let scoped = load_subject_taste(&library, &subject, &opts).await.unwrap();
        let mut titles: Vec<&str> = scoped.books.iter().map(|b| b.title.as_str()).collect();
        titles.sort_unstable();
        assert_eq!(titles, ["Alice Book", "Bob Book"]);
        assert_eq!(scoped.owned, operator.owned, "a hidden work is still held");

        // The same for a member with a book of her own, whose taste the
        // rest of the library blends into.
        let ana = alice.user_id.unwrap();
        set_patron_scope(&library, ana, no_horror()).await.unwrap();
        let hers = load_subject_taste(&library, &DiscoverSubject::User(ana), &opts)
            .await
            .unwrap();
        assert_eq!(hers.scope, SeedScope::Own);
        let mut titles: Vec<&str> = hers.books.iter().map(|b| b.title.as_str()).collect();
        titles.sort_unstable();
        assert_eq!(titles, ["Alice Book", "Bob Book"]);
        assert!(hers.wish_work_ids.is_empty());
    }

    /// A patron who signs in locally, with no linked identity and nothing
    /// rated, can still keep the library's books out of their taste.
    #[tokio::test]
    async fn a_patron_with_no_identity_can_turn_the_library_off() {
        let (library, _alice) = two_member_library().await;
        let opts = RecommendOptions::default();
        let local = library
            .create_user(bookclerk_library::UserRole::Member, Some("Lo"), None)
            .await
            .unwrap();
        let subject = DiscoverSubject::User(local.id);
        let before = load_subject_taste(&library, &subject, &opts).await.unwrap();
        assert_eq!(before.scope, SeedScope::Household);
        assert_eq!(before.books.len(), 2);

        library
            .set_taste_library_prior(&subject, bookclerk_library::LibraryPrior::Off)
            .await
            .unwrap();
        let off = load_subject_taste(&library, &subject, &opts).await.unwrap();
        assert_eq!(off.scope, SeedScope::Own);
        assert!(off.books.is_empty() && off.listening.is_empty());
        assert!(off.wish_work_ids.is_empty());
        assert_eq!(off.owned, before.owned);

        // The operator's taste is the household's; the setting is not
        // theirs to turn off.
        library
            .set_taste_library_prior(
                &DiscoverSubject::Operator,
                bookclerk_library::LibraryPrior::Off,
            )
            .await
            .unwrap();
        let operator = load_subject_taste(&library, &DiscoverSubject::Operator, &opts)
            .await
            .unwrap();
        assert_eq!(operator.books.len(), 2);
    }

    /// An open wish of `identity` for the book with `isbn`.
    async fn wish_of(
        library: &LibraryStore,
        identity: i64,
        title: &str,
        isbn: &str,
    ) -> bookclerk_library::TitleRequestRecord {
        library
            .create_title_request(&bookclerk_library::NewTitleRequest {
                uuid: None,
                identity_id: Some(identity),
                title: title.into(),
                authors: Some("Ann Author".into()),
                asin: None,
                isbn: Some(isbn.into()),
                notes: None,
                status: RequestStatus::Open,
                resolved_edition_id: None,
                cover_url: None,
            })
            .await
            .unwrap()
    }

    /// Every way a work reaches a taste, by title: the seed works of the
    /// profile, the liked authors' books, the titles asked of the stores
    /// and the wish shelves.
    struct Reach {
        /// Works that seed the profile and the scores.
        seeds: std::collections::BTreeSet<String>,
        /// Titles the storefronts are asked about.
        asked: Vec<String>,
        /// Titles wish shelves are named after.
        wish_shelves: Vec<String>,
        /// Series the taste has an affinity for.
        series: Vec<String>,
    }

    impl Reach {
        /// Where the works of `subject`'s taste reach.
        async fn of(library: &LibraryStore, subject: &DiscoverSubject) -> (SubjectTaste, Self) {
            let opts = RecommendOptions::default();
            let taste = load_subject_taste(library, subject, &opts).await.unwrap();
            let stored = StoredTaste::of(&taste);
            let reach = Self {
                seeds: profile_seeds(subject, &taste).into_keys().collect(),
                asked: taste
                    .store_seeds(&opts, None)
                    .into_iter()
                    .map(|seed| seed.seed.title)
                    .collect(),
                wish_shelves: stored.shelf.wish_titles.clone(),
                series: stored.scores.series_affinity.keys().cloned().collect(),
            };
            (taste, reach)
        }

        /// Whether `work`, titled `title`, reaches the taste anywhere.
        fn has(&self, work: &str, title: &str) -> bool {
            self.seeds.contains(work)
                || self.asked.iter().any(|asked| asked == title)
                || self.wish_shelves.iter().any(|shelf| shelf == title)
        }
    }

    /// One decision for every use of a work: a wish for a book the person
    /// left out, or rated low, seeds no profile, is asked of no store and
    /// names no shelf, whether or not they also hold or finished it. The
    /// wish, the holding and the listening stay as they were.
    #[tokio::test]
    async fn a_work_left_out_or_rated_low_reaches_the_taste_nowhere() {
        let (library, alice) = two_member_library().await;
        let ana = alice.user_id.unwrap();
        let subject = DiscoverSubject::User(ana);
        // A wish for a book nobody holds, and one for her own book.
        let wished = wish_of(&library, alice.id, "Hail Mary", "9780000000099").await;
        let own_wish = wish_of(&library, alice.id, "Alice Book", "9780000000001").await;
        let (taste, before) = Reach::of(&library, &subject).await;
        let hers = taste
            .books
            .iter()
            .find(|book| book.title == "Alice Book")
            .unwrap()
            .work_id
            .clone();
        assert_eq!(own_wish.work_id, hers, "the wish is for the work she holds");
        assert!(before.has(&wished.work_id, "Hail Mary"));
        assert!(before.seeds.contains(&wished.work_id));
        assert!(before.asked.iter().any(|title| title == "Hail Mary"));
        assert!(before.wish_shelves.iter().any(|title| title == "Hail Mary"));
        assert!(before.has(&hers, "Alice Book"));
        // She listened to her book, in two rows of one work.
        for item in ["i1", "i2"] {
            library
                .upsert_listening_progress(&listen(Some(alice.id), "oidc", "alice", item, &hers))
                .await
                .unwrap();
        }
        let (listened, _) = Reach::of(&library, &subject).await;
        assert_eq!(listened.listening.len(), 2);
        let weights =
            crate::recommend::seed_weights(&listened.books, &listened.weights, &listened.listening);
        let mut one = listened.clone();
        one.listening.truncate(1);
        let once = crate::recommend::seed_weights(&one.books, &one.weights, &one.listening);
        assert_eq!(weights[&hers], once[&hers], "a second row adds nothing");

        // A wished-only work left out.
        let leave_out = |work: &str| {
            let work = bookclerk_library::TasteWorkId::parse(work).unwrap();
            let library = &library;
            let subject = &subject;
            async move {
                library
                    .set_taste_exclusion(subject, &work, true)
                    .await
                    .unwrap();
            }
        };
        leave_out(&wished.work_id).await;
        let (_, after) = Reach::of(&library, &subject).await;
        assert!(!after.has(&wished.work_id, "Hail Mary"));
        assert!(after.has(&hers, "Alice Book"), "her own book still does");
        // An owned-and-wished work left out: neither the holding, the
        // listening nor the wish brings it back.
        leave_out(&hers).await;
        let (taste, after) = Reach::of(&library, &subject).await;
        assert!(!after.has(&hers, "Alice Book"));
        assert!(taste
            .listening
            .iter()
            .all(|row| row.work_id.as_deref() != Some(&hers)));
        // Nothing was deleted: the wishes are open, the book is held and
        // the listening is recorded.
        let open = library
            .list_title_requests(Some(RequestStatus::Open))
            .await
            .unwrap();
        assert_eq!(open.len(), 2);
        assert_eq!(taste.owned, before_owned(&library).await);
        assert_eq!(
            library.list_listening_progress(None).await.unwrap().len(),
            2
        );

        // Back in, then rated low after finishing it: the rating counts
        // over the finish, the listening and the wish.
        for work in [&wished.work_id, &hers] {
            library
                .set_taste_exclusion(
                    &subject,
                    &bookclerk_library::TasteWorkId::parse(work).unwrap(),
                    false,
                )
                .await
                .unwrap();
        }
        let (_, back) = Reach::of(&library, &subject).await;
        assert!(back.has(&hers, "Alice Book") && back.has(&wished.work_id, "Hail Mary"));
        library
            .set_user_title_state(
                ana,
                &hers,
                &bookclerk_library::UserBookFields {
                    is_finished: Some(true),
                    rating_overall: Some(1.0),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        let (taste, low) = Reach::of(&library, &subject).await;
        assert!(!low.has(&hers, "Alice Book"), "a low rating over a wish");
        assert!(taste
            .listening
            .iter()
            .all(|row| row.work_id.as_deref() != Some(&hers)));
        assert!(
            low.has(&wished.work_id, "Hail Mary"),
            "the other wish stays"
        );
        assert!(low.series.is_empty());
        // Someone else's low rating of a book she wishes for does not
        // undo her wish.
        let ben = library
            .create_user(bookclerk_library::UserRole::Member, Some("Ben"), None)
            .await
            .unwrap();
        library
            .set_user_title_state(
                ben.id,
                &wished.work_id,
                &bookclerk_library::UserBookFields {
                    rating_overall: Some(1.0),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        let (_, still) = Reach::of(&library, &subject).await;
        assert!(still.has(&wished.work_id, "Hail Mary"));
        // Her own low rating of it does, though nobody holds the book.
        library
            .set_user_title_state(
                ana,
                &wished.work_id,
                &bookclerk_library::UserBookFields {
                    rating_overall: Some(2.0),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        let (_, rated) = Reach::of(&library, &subject).await;
        assert!(!rated.has(&wished.work_id, "Hail Mary"));
    }

    /// The identifiers the library holds, as the operator's taste reads
    /// them.
    async fn before_owned(library: &LibraryStore) -> OwnedIdentities {
        load_subject_taste(
            library,
            &DiscoverSubject::Operator,
            &RecommendOptions::default(),
        )
        .await
        .unwrap()
        .owned
    }

    /// A person who signs in locally, with no store account linked and
    /// nothing rated, stands on the library's books; a work they leave
    /// out is no seed of theirs and is asked of no store for them.
    #[tokio::test]
    async fn an_exclusion_counts_for_someone_with_no_linked_account() {
        let (library, _) = two_member_library().await;
        let lo = library
            .create_user(bookclerk_library::UserRole::Member, Some("Lo"), None)
            .await
            .unwrap();
        let subject = DiscoverSubject::User(lo.id);
        let (taste, before) = Reach::of(&library, &subject).await;
        assert_eq!(taste.scope, SeedScope::Household);
        let bobs = taste
            .books
            .iter()
            .find(|book| book.title == "Bob Book")
            .unwrap()
            .work_id
            .clone();
        assert!(before.has(&bobs, "Bob Book"));
        assert!(before.asked.iter().any(|title| title == "Bob Book"));
        library
            .set_taste_exclusion(
                &subject,
                &bookclerk_library::TasteWorkId::parse(&bobs).unwrap(),
                true,
            )
            .await
            .unwrap();
        let (taste, after) = Reach::of(&library, &subject).await;
        assert!(!after.has(&bobs, "Bob Book"));
        assert!(after.has(&taste.books[0].work_id, "Alice Book"));
        // The operator's taste is as it was.
        let (_, operator) = Reach::of(&library, &DiscoverSubject::Operator).await;
        assert!(operator.has(&bobs, "Bob Book"));
    }

    /// A visit does not bring back a book the person left out of their
    /// taste.
    #[tokio::test]
    async fn a_visited_work_left_out_shapes_no_taste() {
        let (library, alice) = two_member_library().await;
        let ana = alice.user_id.unwrap();
        let subject = DiscoverSubject::User(ana);
        let bobs = library
            .taste_titles()
            .await
            .unwrap()
            .into_iter()
            .find(|book| book.title == "Bob Book")
            .unwrap()
            .work_id;
        let consent = bookclerk_library::engagement::EngagementConsent {
            visits: true,
            taste: true,
            opens: false,
        };
        library.set_engagement_consent(ana, consent).await.unwrap();
        library
            .record_discover_visit(ana, "similar", &bobs, Utc::now())
            .await
            .unwrap();
        let visited = || async {
            load_subject_taste(&library, &subject, &RecommendOptions::default())
                .await
                .unwrap()
                .visited_work_ids
        };
        assert_eq!(visited().await, std::slice::from_ref(&bobs));
        let work = bookclerk_library::TasteWorkId::parse(&bobs).unwrap();
        for (left_out, seeds) in [(true, Vec::new()), (false, vec![bobs.clone()])] {
            library
                .set_taste_exclusion(&subject, &work, left_out)
                .await
                .unwrap();
            assert_eq!(visited().await, seeds, "left out: {left_out}");
        }
    }

    /// A visited book nobody holds is a seed while the patron's scope admits
    /// its store listing and they have not rated it low.
    #[tokio::test]
    async fn a_visited_unheld_work_is_judged_by_its_listing_and_rating() {
        use bookclerk_control_plane::{
            set_patron_scope, PatronScope, RuleEffect, ScopeField, ScopeRule,
        };
        let (library, alice) = two_member_library().await;
        let ana = alice.user_id.unwrap();
        let subject = DiscoverSubject::User(ana);
        let listing = bookclerk_resolve::Listing::from_draft(&bookclerk_resolve::ListingDraft {
            plugin_key: "libro".into(),
            marketplace: Some("us".into()),
            product_id: "far-1".into(),
            work_kind: Some(bookclerk_resolve::WorkKind::Book),
            expression_kind: Some(bookclerk_resolve::ExpressionKind::Narration),
            media_kind: Some(bookclerk_resolve::MediaKind::Audio),
            language: Some("en".into()),
            title: "Far Book".into(),
            categories: Some("Fantasy".into()),
            ..Default::default()
        })
        .unwrap();
        // A scope is read against the library's page index.
        let held: Vec<String> = library
            .taste_titles()
            .await
            .unwrap()
            .into_iter()
            .map(|book| book.work_id)
            .collect();
        library.refresh_library_works(&held).await.unwrap();
        library.record_catalog_listing(&listing).await.unwrap();
        let far = library
            .list_works_page(None, 100)
            .await
            .unwrap()
            .into_iter()
            .find(|work| work.title == "Far Book")
            .unwrap()
            .id;
        let consent = bookclerk_library::engagement::EngagementConsent {
            visits: true,
            taste: true,
            opens: false,
        };
        library.set_engagement_consent(ana, consent).await.unwrap();
        library
            .record_discover_visit(ana, "similar", &far, Utc::now())
            .await
            .unwrap();
        let visited = || async {
            load_subject_taste(&library, &subject, &RecommendOptions::default())
                .await
                .unwrap()
                .visited_work_ids
        };
        for (hides, seeds) in [("Fantasy", Vec::new()), ("Horror", vec![far.clone()])] {
            let scope = PatronScope {
                rules: vec![ScopeRule {
                    field: ScopeField::Genre,
                    value: hides.into(),
                    effect: RuleEffect::Exclude,
                }],
                explicit: Default::default(),
            };
            set_patron_scope(&library, ana, Some(scope)).await.unwrap();
            assert_eq!(visited().await, seeds, "hides {hides}");
        }
        for (rating, seeds) in [(1.0, Vec::new()), (4.0, vec![far.clone()])] {
            let fields = bookclerk_library::UserBookFields {
                rating_overall: Some(rating),
                ..Default::default()
            };
            library
                .set_user_title_state(ana, &far, &fields)
                .await
                .unwrap();
            assert_eq!(visited().await, seeds, "rated {rating}");
        }
    }

    /// A wish for a book of a kind the person may not see shapes nothing
    /// of their taste either.
    #[tokio::test]
    async fn a_wish_for_a_hidden_work_shapes_no_taste() {
        use bookclerk_control_plane::{
            set_patron_scope, PatronScope, RuleEffect, ScopeField, ScopeRule,
        };
        let (library, alice) = two_member_library().await;
        let ana = alice.user_id.unwrap();
        let subject = DiscoverSubject::User(ana);
        library
            .upsert_account("libro", "cy@example.com", "us", None, true, "libro")
            .await
            .unwrap();
        let mut book =
            bookclerk_library::NewBook::minimal("c1", "cy@example.com", "us", "Grim Book");
        book.source = "libro".into();
        book.plugin_key = "libro".into();
        book.asin = None;
        book.isbn = Some("9780000000003".into());
        book.categories = Some("Horror".into());
        library.upsert_book(&book).await.unwrap();
        let grim = wish_of(&library, alice.id, "Grim Book", "9780000000003").await;
        let (_, open) = Reach::of(&library, &subject).await;
        assert!(open.has(&grim.work_id, "Grim Book"));
        set_patron_scope(
            &library,
            ana,
            Some(PatronScope {
                rules: vec![ScopeRule {
                    field: ScopeField::Genre,
                    value: "Horror".into(),
                    effect: RuleEffect::Exclude,
                }],
                explicit: Default::default(),
            }),
        )
        .await
        .unwrap();
        let (_, scoped) = Reach::of(&library, &subject).await;
        assert!(!scoped.has(&grim.work_id, "Grim Book"));
    }

    /// A scope cannot judge a book nobody holds, so a scoped patron's
    /// wish for one still shapes their taste.
    #[tokio::test]
    async fn a_scoped_patrons_wish_for_an_unheld_work_shapes_their_taste() {
        use bookclerk_control_plane::{
            set_patron_scope, PatronScope, RuleEffect, ScopeField, ScopeRule,
        };
        let (library, alice) = two_member_library().await;
        let ana = alice.user_id.unwrap();
        let subject = DiscoverSubject::User(ana);
        let far = wish_of(&library, alice.id, "Far Book", "9780000000004").await;
        assert!(!far.work_id.is_empty(), "the wish names a work");
        set_patron_scope(
            &library,
            ana,
            Some(PatronScope {
                rules: vec![ScopeRule {
                    field: ScopeField::Genre,
                    value: "Horror".into(),
                    effect: RuleEffect::Exclude,
                }],
                explicit: Default::default(),
            }),
        )
        .await
        .unwrap();
        let (_, scoped) = Reach::of(&library, &subject).await;
        assert!(scoped.has(&far.work_id, "Far Book"));
    }

    /// A work a member left out is no seed, and with the library's books
    /// turned off only their own make their taste.
    #[tokio::test]
    async fn a_members_choices_decide_what_their_taste_is_built_from() {
        let (library, alice) = two_member_library().await;
        let opts = RecommendOptions::default();
        let subject = DiscoverSubject::User(alice.user_id.unwrap());
        let before = load_subject_taste(&library, &subject, &opts).await.unwrap();
        let hers = before.books[0].work_id.clone();
        assert_eq!(before.books.len(), 2);

        library
            .set_taste_library_prior(&subject, bookclerk_library::LibraryPrior::Off)
            .await
            .unwrap();
        let alone = load_subject_taste(&library, &subject, &opts).await.unwrap();
        let titles: Vec<&str> = alone.books.iter().map(|b| b.title.as_str()).collect();
        assert_eq!(titles, ["Alice Book"], "nothing of the library's");
        assert!(alone.weights.is_empty());

        // Without her one book she has nothing of her own, and the
        // library may not stand in: an empty taste of her own.
        let left_out = bookclerk_library::TasteWorkId::parse(&hers).unwrap();
        library
            .set_taste_exclusion(&subject, &left_out, true)
            .await
            .unwrap();
        let empty = load_subject_taste(&library, &subject, &opts).await.unwrap();
        assert_eq!(empty.scope, SeedScope::Own);
        assert!(empty.books.is_empty() && empty.wish_work_ids.is_empty());
        assert_eq!(empty.owned, before.owned, "a work left out is still held");

        // With the library back, its books stand in without that work.
        library
            .set_taste_library_prior(&subject, bookclerk_library::LibraryPrior::On)
            .await
            .unwrap();
        let stood_in = load_subject_taste(&library, &subject, &opts).await.unwrap();
        let titles: Vec<&str> = stood_in.books.iter().map(|b| b.title.as_str()).collect();
        assert_eq!(titles, ["Bob Book"]);
        // Another member's taste is as it was.
        let operator = load_subject_taste(&library, &DiscoverSubject::Operator, &opts)
            .await
            .unwrap();
        assert_eq!(operator.books.len(), 2);
    }

    /// A first wish adds a seed to the household taste the member already
    /// had instead of replacing it, so their shelves stay.
    #[tokio::test]
    async fn a_wish_alone_keeps_the_household_taste_behind_it() {
        let (library, _) = two_member_library().await;
        let carol = library
            .upsert_portal_identity("oidc", "carol", Some("Carol"))
            .await
            .unwrap();
        library
            .create_title_request(&bookclerk_library::NewTitleRequest {
                uuid: None,
                identity_id: Some(carol.id),
                title: "Hail Mary".into(),
                authors: Some("Andy Weir".into()),
                asin: None,
                isbn: None,
                notes: None,
                status: RequestStatus::Open,
                resolved_edition_id: None,
                cover_url: None,
            })
            .await
            .unwrap();
        // Alice's listening to her own book blends in with that book.
        let alice_book = library
            .all_acquire_titles(None)
            .await
            .unwrap()
            .into_iter()
            .find(|b| b.title == "Alice Book")
            .unwrap()
            .holding_id;
        library
            .upsert_listening_progress(&listen(
                None,
                "oidc",
                "alice",
                "i1",
                &work_of(&library, &alice_book).await,
            ))
            .await
            .unwrap();
        let taste = load_subject_taste(
            &library,
            &DiscoverSubject::Portal(carol.id),
            &RecommendOptions::default(),
        )
        .await
        .unwrap();
        assert_eq!(taste.scope, SeedScope::Own);
        assert_eq!(taste.books.len(), 2, "both household books blend in");
        assert_eq!(taste.listening.len(), 1, "household listening blends in");
        assert_eq!(
            taste.listening[0].work_id.as_deref(),
            Some(work_of(&library, &alice_book).await.as_str())
        );
        assert!(taste
            .books
            .iter()
            .all(|b| taste.weights.get(&b.work_id) == Some(&HOUSEHOLD_BLEND_WEIGHT)));
        assert_eq!(taste.wish_titles, vec!["Hail Mary"]);
        assert_eq!(taste.wishlist.len(), 1);
    }

    /// The work the library title (holding) `holding_id` resolves to.
    async fn work_of(library: &LibraryStore, holding_id: &str) -> String {
        library.work_of_holding(holding_id).await.unwrap().unwrap()
    }

    /// A listening row on `work_id` for `(provider, external)`.
    fn listen(
        identity_id: Option<i64>,
        provider: &str,
        external: &str,
        item: &str,
        work_id: &str,
    ) -> bookclerk_library::NewListeningProgress {
        bookclerk_library::NewListeningProgress {
            identity_id,
            provider: provider.to_string(),
            external_user_id: external.to_string(),
            work_id: work_id.to_string(),
            edition_id: None,
            external_item_id: item.to_string(),
            progress: Some(0.5),
            current_time_seconds: Some(3_600.0),
            duration_seconds: Some(7_200.0),
            is_finished: false,
            last_listened_at: None,
        }
    }

    /// A member's own books carry their own finishes and ratings, and the
    /// household's blended books carry everyone's; another member's state
    /// never lands on the member's own book.
    #[tokio::test]
    async fn a_members_own_books_carry_their_own_state() {
        let (library, alice) = two_member_library().await;
        let ana = alice.user_id.expect("a signed-in identity has a user");
        let ben = library
            .create_user(bookclerk_library::UserRole::Member, Some("Ben"), None)
            .await
            .unwrap();
        let books = library.all_acquire_titles(None).await.unwrap();
        let work_titled = |title: &str| {
            books
                .iter()
                .find(|b| b.title == title)
                .map(|b| b.holding_id.clone())
                .unwrap()
        };
        let alice_work = work_of(&library, &work_titled("Alice Book")).await;
        let bob_work = work_of(&library, &work_titled("Bob Book")).await;
        let rate = |user: i64, work: String, finished: bool| {
            let library = &library;
            async move {
                library
                    .set_user_title_state(
                        user,
                        &work,
                        &bookclerk_library::UserBookFields {
                            is_finished: Some(finished),
                            rating_overall: Some(if finished { 5.0 } else { 3.0 }),
                            ..Default::default()
                        },
                    )
                    .await
                    .unwrap();
            }
        };
        rate(ben.id, alice_work.clone(), true).await;
        rate(ben.id, bob_work.clone(), true).await;
        let taste = load_subject_taste(
            &library,
            &DiscoverSubject::User(ana),
            &RecommendOptions::default(),
        )
        .await
        .unwrap();
        assert_eq!(taste.scope, SeedScope::Own);
        let own = taste
            .books
            .iter()
            .find(|b| b.work_id == alice_work)
            .unwrap();
        assert!(!own.is_finished, "Ben's finish is not Ana's");
        assert_eq!(own.rating_overall, None);
        let blended = taste.books.iter().find(|b| b.work_id == bob_work).unwrap();
        assert!(
            blended.is_finished,
            "a household book carries the household's state"
        );

        rate(ana, alice_work.clone(), false).await;
        let taste = load_subject_taste(
            &library,
            &DiscoverSubject::User(ana),
            &RecommendOptions::default(),
        )
        .await
        .unwrap();
        let own = taste
            .books
            .iter()
            .find(|b| b.work_id == alice_work)
            .unwrap();
        assert_eq!(own.rating_overall, Some(3.0));

        // A book she rated low is no part of what she likes, though she
        // holds it: it leaves her taste, and with it her only book, so the
        // library's stand in at their full blend weight beside none of
        // her own. It still counts as something known of her.
        library
            .set_user_title_state(
                ana,
                &alice_work,
                &bookclerk_library::UserBookFields {
                    is_finished: Some(true),
                    rating_overall: Some(1.0),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        let taste = load_subject_taste(
            &library,
            &DiscoverSubject::User(ana),
            &RecommendOptions::default(),
        )
        .await
        .unwrap();
        assert_eq!(taste.scope, SeedScope::Own);
        assert!(taste.books.iter().all(|b| b.work_id != alice_work));
        assert!(taste.owned == OwnedIdentities::of(&library.taste_titles().await.unwrap()));
        let seeds = crate::recommend::seed_weights(&taste.books, &taste.weights, &taste.listening);
        assert!(!seeds.contains_key(&alice_work));
        let scores =
            crate::recommend::build_taste_scores(&taste.books, &taste.weights, &taste.listening);
        assert!(!scores.seed_work_ids.contains(&alice_work));
        rate(ana, alice_work.clone(), false).await;

        // A local user with no portal identity still has their own state:
        // the works Ben rated are his books, with his ratings alone.
        let taste = load_subject_taste(
            &library,
            &DiscoverSubject::User(ben.id),
            &RecommendOptions::default(),
        )
        .await
        .unwrap();
        assert_eq!(taste.scope, SeedScope::Own);
        let his = taste
            .books
            .iter()
            .find(|b| b.work_id == alice_work)
            .unwrap();
        assert!(his.is_finished);
        assert_eq!(
            his.rating_overall,
            Some(5.0),
            "Ana's 1.0 is not averaged in"
        );
        assert!(taste.weights.is_empty(), "both works are his own");

        // One with no state and no identity gets the household's taste.
        let cara = library
            .create_user(bookclerk_library::UserRole::Member, Some("Cara"), None)
            .await
            .unwrap();
        let taste = load_subject_taste(
            &library,
            &DiscoverSubject::User(cara.id),
            &RecommendOptions::default(),
        )
        .await
        .unwrap();
        assert_eq!(taste.scope, SeedScope::Household);
    }

    #[tokio::test]
    async fn listening_seeds_a_member_by_identity_or_by_provider_and_external_id() {
        let (library, alice) = two_member_library().await;
        let opts = RecommendOptions::default();
        let bob_book = library
            .all_acquire_titles(None)
            .await
            .unwrap()
            .into_iter()
            .find(|b| b.title == "Bob Book")
            .unwrap()
            .holding_id;
        let bob_work = work_of(&library, &bob_book).await;
        let carol = library
            .upsert_portal_identity("oidc", "carol", Some("Carol"))
            .await
            .unwrap();
        // Rows that are not Carol's: the same external id on another provider,
        // and a row attributed to Alice that reuses Carol's external id.
        for row in [
            listen(None, "abs", "carol", "i1", &bob_work),
            listen(Some(alice.id), "oidc", "carol", "i2", &bob_work),
        ] {
            library.upsert_listening_progress(&row).await.unwrap();
        }
        let none = load_subject_taste(&library, &DiscoverSubject::Portal(carol.id), &opts)
            .await
            .unwrap();
        assert_eq!(none.scope, SeedScope::Household);
        // The household fallback keeps the household's listening.
        assert_eq!(none.listening.len(), 2);

        // A legacy row on Carol's own provider and external id is hers, and
        // the book she listened to seeds her fetch without her owning it.
        library
            .upsert_listening_progress(&listen(None, "oidc", "carol", "i3", &bob_work))
            .await
            .unwrap();
        let taste = load_subject_taste(&library, &DiscoverSubject::Portal(carol.id), &opts)
            .await
            .unwrap();
        assert_eq!(taste.scope, SeedScope::Own);
        assert_eq!(taste.listening.len(), 1);
        let titles: Vec<&str> = taste.books.iter().map(|b| b.title.as_str()).collect();
        assert_eq!(
            titles,
            vec!["Bob Book", "Alice Book"],
            "her own listen first"
        );
        assert!(!taste.weights.contains_key(&taste.books[0].work_id));
        assert!(taste.weights.contains_key(&taste.books[1].work_id));
    }

    /// A card another install sends: one Audible edition, priced.
    fn linked_card(origin: &str, hops: u8, asin: &str) -> bookclerk_node_proto::LinkedCard {
        bookclerk_node_proto::LinkedCard {
            origin: origin.into(),
            origin_label: (hops == 2).then(|| "Sam's library".to_string()),
            hops,
            position: 0,
            catalog: None,
            metadata: bookclerk_node_proto::CatalogMetadata {
                title: format!("Linked {asin}"),
                authors: Some("Lin Author".into()),
                ..bookclerk_node_proto::CatalogMetadata::default()
            },
            cover_url: None,
            editions: vec![bookclerk_node_proto::LinkedEdition {
                store: "audible".into(),
                marketplace: "us".into(),
                product_id: asin.into(),
                asin: Some(asin.into()),
                isbn: None,
                url: Some(format!("https://www.audible.com/pd/{asin}")),
                price: Some(bookclerk_node_proto::LinkedPrice {
                    cents: 2499,
                    currency: "USD".into(),
                    label: Some("$24.99".into()),
                }),
            }],
        }
    }

    #[tokio::test]
    async fn a_linked_librarys_picks_rank_here_and_travel_one_hop_on() {
        let (library, alice) = two_member_library().await;
        let user = alice.user_id.unwrap();
        let subject = DiscoverSubject::User(user);
        let link = "library:lib-a";
        library.bind_person_link(link, user).await.unwrap();
        let mut two_stores = linked_card("lib-a", 1, "B0LINKED01");
        // One book on two stores: the same ISBN makes them one edition.
        two_stores.editions[0].isbn = Some("9780000000017".into());
        two_stores
            .editions
            .push(bookclerk_node_proto::LinkedEdition {
                store: "libro".into(),
                marketplace: String::new(),
                product_id: "9780000000017".into(),
                asin: None,
                isbn: Some("9780000000017".into()),
                url: Some("https://libro.fm/audiobooks/9780000000017".into()),
                price: None,
            });
        let cards = vec![
            two_stores,
            // This install's own pick, sent back: dropped.
            linked_card("lib-self", 1, "B0LINKED02"),
            // Ranked by a third library and carried by lib-a.
            linked_card("lib-c", 2, "B0LINKED03"),
        ];
        let stored = library
            .store_linked_cards(link, user, "lib-self", "books.example", &cards, Utc::now())
            .await
            .unwrap();
        assert_eq!(stored, 2);
        // Bound to nobody else: another person's link stores nothing.
        assert_eq!(
            library
                .store_linked_cards(link, user + 1, "lib-self", "x", &cards, Utc::now())
                .await
                .unwrap(),
            0
        );

        let mut registry = SourceRegistry::new();
        registry.register(std::sync::Arc::new(FakeStore {
            id: "up",
            instance: None,
            deals: Some(vec!["d1"]),
            calls: std::sync::Arc::default(),
            price_calls: std::sync::Arc::default(),
            related: false,
        }));
        let opts = RecommendOptions::default();
        fetch_subject_candidates(&library, &registry, &subject, &opts)
            .await
            .unwrap();
        rank_subject_feed(&library, &registry, &subject, &opts)
            .await
            .unwrap();
        let read =
            stored_subject_feed(&library, &subject, &[], &FeedWindow::Rows(usize::MAX), None)
                .await
                .unwrap()
                .unwrap();
        let items: Vec<_> = read.feed.shelves.iter().flat_map(|s| &s.items).collect();
        let linked = items
            .iter()
            .find(|c| c.candidate_source.as_deref() == Some("library:lib-a"))
            .expect("the linked library's pick is on a shelf");
        assert_eq!(linked.title, "Linked B0LINKED01");
        assert_eq!(
            linked.reasons.first().map(String::as_str),
            Some("Picked from the stores of books.example")
        );
        let hint = &linked.purchase_hints[0];
        assert_eq!(
            (hint.source.as_str(), hint.product_id.as_str()),
            ("audible", "B0LINKED01")
        );
        assert_eq!(
            hint.url.as_deref(),
            Some("https://www.audible.com/pd/B0LINKED01")
        );
        assert_eq!(hint.price_cents, Some(2499));
        assert!(linked
            .store_editions
            .iter()
            .all(|e| !e.source.starts_with("library:")));
        // Every store the card came with keeps its link here, even with no
        // plugin for it.
        let query = crate::purchase::PurchaseHintsQuery {
            title: linked.title.clone(),
            candidate_source: linked.candidate_source.clone(),
            candidate_product_id: linked.candidate_product_id.clone(),
            store_editions: linked.store_editions.clone(),
            ..crate::purchase::PurchaseHintsQuery::default()
        };
        let answered = crate::purchase::resolve_purchase_hints_batch(
            &SourceRegistry::new(),
            Some(&library),
            &[query],
            crate::purchase::StoreWait::AllStores,
        )
        .await;
        let stores: std::collections::BTreeSet<String> = answered[0]
            .as_ref()
            .unwrap()
            .hints
            .iter()
            .map(|h| h.source.clone())
            .collect();
        assert!(
            stores.contains("audible") && stores.contains("libro"),
            "{stores:?}"
        );
        let carried = items
            .iter()
            .find(|c| c.candidate_source.as_deref() == Some("library:lib-c"))
            .expect("a card the link carried from a third library");
        assert_eq!(
            carried.reasons.first().map(String::as_str),
            Some("Picked from the stores of Sam's library")
        );
        assert!(items
            .iter()
            .all(|c| c.candidate_source.as_deref() != Some("library:lib-self")));

        // Shared on: own picks as hop 1, lib-a's as hop 2 under this
        // install's name for that link, lib-c's not at all.
        let labels: HashMap<String, String> =
            HashMap::from([(link.to_string(), "Riley's library".to_string())]);
        let shared = crate::linked_feed_for(&library, user, "lib-self", Some("lib-x"), &labels)
            .await
            .unwrap();
        assert!(!shared.refreshing);
        assert_eq!(
            bookclerk_node_proto::linked_cards_problem(&shared.cards),
            None
        );
        let from_a = shared
            .cards
            .iter()
            .find(|c| c.origin == "lib-a")
            .expect("lib-a's pick goes on");
        assert_eq!(from_a.hops, 2);
        assert_eq!(from_a.origin_label.as_deref(), Some("Riley's library"));
        assert_eq!(from_a.editions[0].product_id, "B0LINKED01");
        // Its other store goes on too, found under its linked key.
        assert!(
            from_a
                .editions
                .iter()
                .any(|e| e.store == "libro" && e.product_id == "9780000000017"),
            "{:?}",
            from_a.editions
        );
        assert_eq!(
            from_a.editions[0].price.as_ref().map(|p| p.cents),
            Some(2499)
        );
        assert!(
            shared.cards.iter().all(|c| c.origin != "lib-c"),
            "two hops at most"
        );
        let own = shared
            .cards
            .iter()
            .find(|c| c.origin == "lib-self")
            .expect("this install's own pick");
        assert_eq!(own.hops, 1);
        assert_eq!(own.origin_label, None);
        assert_eq!(own.editions[0].store, "up");
        // Never back to the library that ranked it.
        let back = crate::linked_feed_for(&library, user, "lib-self", Some("lib-a"), &labels)
            .await
            .unwrap();
        assert!(back.cards.iter().all(|c| c.origin != "lib-a"));

        // Leaving the link takes its cards with it, from the stored feed
        // too, before the next ranking.
        library.forget_person_link(link).await.unwrap();
        let read =
            stored_subject_feed(&library, &subject, &[], &FeedWindow::Rows(usize::MAX), None)
                .await
                .unwrap()
                .unwrap();
        assert!(read.feed.shelves.iter().flat_map(|s| &s.items).all(|c| !c
            .candidate_source
            .as_deref()
            .is_some_and(|s| s.starts_with("library:"))));
        assert!(library
            .list_discover_candidates(&subject)
            .await
            .unwrap()
            .iter()
            .all(|row| !row.store_key.starts_with("linked:")));
    }

    #[tokio::test]
    async fn a_ranked_feed_is_stored_and_read_without_hidden_shelves() {
        let (library, alice) = two_member_library().await;
        let subject = DiscoverSubject::User(alice.user_id.unwrap());
        let mut registry = SourceRegistry::new();
        registry.register(std::sync::Arc::new(FakeStore {
            id: "up",
            instance: None,
            deals: Some(vec!["d1", "d2", "d3"]),
            calls: std::sync::Arc::default(),
            price_calls: std::sync::Arc::default(),
            related: false,
        }));
        let opts = RecommendOptions::default();
        assert!(
            stored_subject_feed(&library, &subject, &[], &FeedWindow::Rows(usize::MAX), None)
                .await
                .unwrap()
                .is_none()
        );

        let fetched = fetch_subject_candidates(&library, &registry, &subject, &opts)
            .await
            .unwrap();
        // Alice's book and Bob's blended-in book each seed an expand call;
        // the deals come regardless, and every candidate was priced in the
        // same fetch.
        assert_eq!(fetched.seeds, 2);
        assert_eq!(fetched.candidates, 5);
        assert_eq!(fetched.priced, 5);
        let stored = library.list_discover_candidates(&subject).await.unwrap();
        let now = Utc::now();
        assert!(stored
            .iter()
            .all(|c| { candidate_from_stored(c, now).price_label.as_deref() == Some("$12.34") }));
        // The prices live once, on the listings, for every subject.
        assert!(stored
            .iter()
            .all(|c| { c.listing.offer(OfferAudience::NonMember).is_some() }));
        let near = stored
            .iter()
            .map(|c| candidate_from_stored(c, now))
            .find(|c| c.product_id == "near-a1")
            .unwrap();
        assert_eq!(near.seed_title.as_deref(), Some("Alice Book"));
        let ranked = rank_subject_feed(&library, &registry, &subject, &opts)
            .await
            .unwrap();
        assert_eq!(ranked.scope, SeedScope::Own);
        assert_eq!(ranked.candidates, 5);
        assert!(ranked.shelves > 0);
        assert!(ranked.cards >= ranked.shelves);
        assert!(ranked.stored_bytes > 0 && ranked.stored_bytes <= STORED_FEED_MAX_BYTES);

        let read =
            stored_subject_feed(&library, &subject, &[], &FeedWindow::Rows(usize::MAX), None)
                .await
                .unwrap()
                .unwrap();
        assert_eq!(read.scope, SeedScope::Own);
        assert_eq!(read.feed.shelves.len(), ranked.shelves);
        assert!(read.candidates_fetched_at.is_some());
        // The state read skips the join: same feed, no blurbs.
        let state = stored_subject_feed_state(&library, &subject)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(state.computed_at, read.computed_at);
        assert_eq!(state.feed.shelves.len(), read.feed.shelves.len());
        assert!(state
            .feed
            .shelves
            .iter()
            .flat_map(|s| &s.items)
            .all(|c| c.description.is_none()));
        // The stored feed leaves the deals' blurbs and covers to the pool,
        // and the read joins them back.
        let raw = library.get_discover_feed(&subject).await.unwrap().unwrap();
        assert!(!raw.feed_json.contains("long blurb"), "{}", raw.feed_json);
        // The feed records what it was scored by.
        let taste = library.get_discover_taste(&subject).await.unwrap().unwrap();
        let scored = read.scored.clone().unwrap();
        assert_eq!(scored.profile_revision, Some(taste.revision.get()));
        assert_eq!(scored.ranking_policy, RANKING_POLICY_VERSION);
        let deals: Vec<_> = read
            .feed
            .shelves
            .iter()
            .flat_map(|s| &s.items)
            .filter(|c| c.title.starts_with("Deal "))
            .collect();
        assert!(!deals.is_empty());
        for card in deals {
            let id = card.candidate_product_id.as_deref().unwrap();
            assert!(card.description.as_deref().unwrap().contains(id));
            assert_eq!(
                card.cover_url.as_deref(),
                Some(format!("https://covers.example/{id}.jpg").as_str())
            );
        }
        // A row window cuts every shelf and keeps how many it holds; a
        // shelf window returns one page of that shelf alone.
        let rows = stored_subject_feed(&library, &subject, &[], &FeedWindow::Rows(1), None)
            .await
            .unwrap()
            .unwrap();
        let widest = read
            .feed
            .shelves
            .iter()
            .max_by_key(|s| s.items.len())
            .unwrap();
        for (cut, full) in rows.feed.shelves.iter().zip(&read.feed.shelves) {
            assert_eq!(cut.items.len(), full.items.len().min(1));
            assert_eq!(cut.total, full.items.len());
        }
        let page = |offset| FeedWindow::Shelf {
            id: widest.id.clone(),
            sort: crate::shelves::ShelfSort::Best,
            offset,
            limit: 1,
        };
        let second = stored_subject_feed(&library, &subject, &[], &page(1), None)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(second.feed.shelves.len(), 1);
        let shelf = &second.feed.shelves[0];
        assert_eq!(shelf.id, widest.id);
        assert_eq!(shelf.total, widest.items.len());
        assert_eq!(
            shelf.items.iter().map(|c| &c.title).collect::<Vec<_>>(),
            widest
                .items
                .iter()
                .skip(1)
                .take(1)
                .map(|c| &c.title)
                .collect::<Vec<_>>()
        );
        // Pages of one order share a revision; a rows read has none.
        assert!(rows.shelf_order.is_none());
        let first = stored_subject_feed(&library, &subject, &[], &page(0), None)
            .await
            .unwrap()
            .unwrap();
        assert!(first.shelf_order.is_some());
        assert_eq!(first.shelf_order, second.shelf_order);
        let card = |key: &str| crate::recommend::Recommendation {
            work_key: key.into(),
            ..crate::recommend::Recommendation::default()
        };
        assert_ne!(
            shelf_order_digest(read.computed_at, &[card("a"), card("b")]),
            shelf_order_digest(read.computed_at, &[card("b"), card("a")]),
            "a reordered shelf is a new revision"
        );
        let missing = FeedWindow::Shelf {
            id: "no-such-shelf".into(),
            sort: crate::shelves::ShelfSort::Best,
            offset: 0,
            limit: 5,
        };
        let none = stored_subject_feed(&library, &subject, &[], &missing, None)
            .await
            .unwrap()
            .unwrap();
        assert!(none.feed.shelves.is_empty());
        let hidden: Vec<String> = read.feed.shelves.iter().map(|s| s.id.clone()).collect();
        let filtered = stored_subject_feed(
            &library,
            &subject,
            &hidden,
            &FeedWindow::Rows(usize::MAX),
            None,
        )
        .await
        .unwrap()
        .unwrap();
        assert!(filtered.feed.shelves.is_empty());

        // A feed another release wrote, which no longer decodes, reads as none.
        library
            .put_discover_feed(&subject, "not json", SeedScope::Own, None)
            .await
            .unwrap();
        assert!(
            stored_subject_feed(&library, &subject, &[], &FeedWindow::Rows(usize::MAX), None)
                .await
                .unwrap()
                .is_none()
        );
        assert!(stored_subject_feed_state(&library, &subject)
            .await
            .unwrap()
            .is_none());
    }

    #[tokio::test]
    async fn a_fetch_without_storefronts_still_refreshes_the_taste() {
        let (library, alice) = two_member_library().await;
        let subject = DiscoverSubject::User(alice.user_id.unwrap());
        let opts = RecommendOptions::default();
        // A fresh but outdated taste, as a ranking stored it before an event.
        library
            .put_discover_taste(&subject, "{}", None, SeedScope::Household)
            .await
            .unwrap();
        refresh_subject_taste(&library, &subject, &opts)
            .await
            .unwrap();
        let row = library.get_discover_taste(&subject).await.unwrap().unwrap();
        assert_eq!(row.seed_scope, SeedScope::Own);
        let taste = StoredTaste::decode(&row.taste_json).unwrap();
        assert!(taste.shelf.owned_sources.contains("libro"));
    }

    /// Stands for a model: a vector says which of three subjects a text
    /// is about, over one large component every vector shares.
    struct ThreeTopics(bookclerk_library::VectorSpace);

    #[async_trait::async_trait]
    impl crate::embed::Embedder for ThreeTopics {
        fn space(&self) -> &bookclerk_library::VectorSpace {
            &self.0
        }

        fn dimensions(&self) -> usize {
            4
        }

        async fn embed(&mut self, texts: &[String]) -> Result<Vec<Vec<f32>>> {
            Ok(texts
                .iter()
                .map(|text| {
                    let text = text.to_lowercase();
                    // A genre line, embedded on its own, is about what
                    // its books are about.
                    let about = |word: &str, genre: &str| {
                        if text.contains(word) || text.contains(genre) {
                            0.5
                        } else {
                            0.1
                        }
                    };
                    vec![
                        0.8,
                        about("dragon", "fantasy"),
                        about("ledger", "business"),
                        about("garden", "nature"),
                    ]
                })
                .collect())
        }
    }

    #[tokio::test]
    async fn books_nobody_finished_or_downloaded_still_make_a_taste() {
        let library = bookclerk_db_testkit_store::sqlite::open_store_memory()
            .await
            .unwrap();
        library
            .upsert_account("audible", "acct", "us", Some("Main"), true, "audible")
            .await
            .unwrap();
        let shelf = [
            ("Dragon Hoard", "Fantasy"),
            ("Dragon Flight", "Fantasy"),
            ("The Ledger", "Business"),
            ("Ledger Lines", "Business"),
        ];
        let mut works = Vec::new();
        for (at, (title, genre)) in shelf.iter().enumerate() {
            let mut book =
                bookclerk_library::NewBook::minimal(format!("B00000{at}"), "acct", "us", *title);
            book.categories = Some((*genre).into());
            let book = library.upsert_book(&book).await.unwrap();
            works.push(work_of(&library, &book.holding_id).await);
        }
        let space = bookclerk_library::VectorSpace {
            model: "@embedder/topics".into(),
            revision: "r1".into(),
            packs: String::new(),
        };
        let subject = DiscoverSubject::Operator;
        let opts = RecommendOptions {
            vectors: crate::embed::VectorSource::new(space.clone(), None),
            ..RecommendOptions::default()
        };
        crate::embed::embed_dirty_works(&library, &mut ThreeTopics(space), None)
            .await
            .unwrap();
        let (_, taste, _) = ranking_taste(&library, &subject, &opts).await.unwrap();
        // Bought and never opened: each is a seed, at half a point.
        for work in &works {
            assert!(taste.scores.seed_work_ids.contains(work), "{work}");
        }
        // Four works make two axes, not none.
        let profile = taste.profile.unwrap();
        let mut names: Vec<&str> = profile.axes.iter().map(|a| a.name.as_str()).collect();
        names.sort_unstable();
        assert_eq!(names, ["Business", "Fantasy"]);
        // Each is evidence of a book held and nothing more.
        assert!(profile
            .axes
            .iter()
            .flat_map(|axis| &axis.members)
            .all(|member| (member.weight - 0.5).abs() < 1e-9
                && member.evidence == [crate::taste_profile::Evidence::Held]));
        assert!(profile.unplaced.is_empty());
    }

    #[tokio::test]
    async fn a_book_nothing_is_known_of_is_a_seed_but_joins_no_axis() {
        let library = bookclerk_db_testkit_store::sqlite::open_store_memory()
            .await
            .unwrap();
        library
            .upsert_account("audible", "acct", "us", Some("Main"), true, "audible")
            .await
            .unwrap();
        let space = bookclerk_library::VectorSpace {
            model: "@embedder/topics".into(),
            revision: "r1".into(),
            packs: String::new(),
        };
        let subject = DiscoverSubject::Operator;
        let opts = RecommendOptions {
            vectors: crate::embed::VectorSource::new(space.clone(), None),
            ..RecommendOptions::default()
        };
        // Two books with only a title: nothing else to go by, so they
        // still make an axis.
        let mut bare = Vec::new();
        for (at, title) in ["Dragon Tales", "Dragon Songs"].iter().enumerate() {
            let book =
                bookclerk_library::NewBook::minimal(format!("B00BARE{at}"), "acct", "us", *title);
            let book = library.upsert_book(&book).await.unwrap();
            bare.push(work_of(&library, &book.holding_id).await);
        }
        crate::embed::embed_dirty_works(&library, &mut ThreeTopics(space.clone()), None)
            .await
            .unwrap();
        let (_, taste, _) = ranking_taste(&library, &subject, &opts).await.unwrap();
        let profile = taste.profile.unwrap();
        let members: Vec<&str> = profile
            .axes
            .iter()
            .flat_map(|axis| &axis.members)
            .map(|member| member.work_id.as_str())
            .collect();
        assert_eq!(members.len(), 2, "{:?}", profile.axes);

        // Among four books with a genre they are the lesser part: seeds
        // of the taste still, members of no axis.
        for (at, (title, genre)) in [
            ("Dragon Hoard", "Fantasy"),
            ("Dragon Flight", "Fantasy"),
            ("The Ledger", "Business"),
            ("Ledger Lines", "Business"),
        ]
        .iter()
        .enumerate()
        {
            let mut book =
                bookclerk_library::NewBook::minimal(format!("B00000{at}"), "acct", "us", *title);
            book.categories = Some((*genre).into());
            library.upsert_book(&book).await.unwrap();
        }
        crate::embed::embed_dirty_works(&library, &mut ThreeTopics(space), None)
            .await
            .unwrap();
        refresh_subject_taste(&library, &subject, &opts)
            .await
            .unwrap();
        let (_, taste, _) = ranking_taste(&library, &subject, &opts).await.unwrap();
        let profile = taste.profile.unwrap();
        let members: Vec<&str> = profile
            .axes
            .iter()
            .flat_map(|axis| &axis.members)
            .map(|member| member.work_id.as_str())
            .collect();
        assert_eq!(members.len(), 4, "{:?}", profile.axes);
        let unplaced: Vec<&str> = profile
            .unplaced
            .iter()
            .map(|member| member.work_id.as_str())
            .collect();
        for work in &bare {
            assert!(taste.scores.seed_work_ids.contains(work));
            assert!(!members.contains(&work.as_str()));
            assert!(unplaced.contains(&work.as_str()), "kept as unplaced");
        }
    }

    /// A ranking reads the profile with the person's importance on its
    /// axes, and builds the taste again after they leave a work out.
    #[tokio::test]
    async fn a_ranking_follows_the_persons_taste_choices() {
        let library = bookclerk_db_testkit_store::sqlite::open_store_memory()
            .await
            .unwrap();
        library
            .upsert_account("audible", "acct", "us", Some("Main"), true, "audible")
            .await
            .unwrap();
        for (at, (title, genre)) in [
            ("Dragon Hoard", "Fantasy"),
            ("Dragon Flight", "Fantasy"),
            ("Dragon Song", "Fantasy"),
            ("The Ledger", "Business"),
            ("Ledger Lines", "Business"),
            ("Ledger Lore", "Business"),
        ]
        .iter()
        .enumerate()
        {
            let mut book =
                bookclerk_library::NewBook::minimal(format!("B00000{at}"), "acct", "us", *title);
            book.categories = Some((*genre).into());
            library.upsert_book(&book).await.unwrap();
        }
        let space = bookclerk_library::VectorSpace {
            model: "@embedder/topics".into(),
            revision: "r1".into(),
            packs: String::new(),
        };
        let subject = DiscoverSubject::Operator;
        let opts = RecommendOptions {
            vectors: crate::embed::VectorSource::new(space.clone(), None),
            ..RecommendOptions::default()
        };
        crate::embed::embed_dirty_works(&library, &mut ThreeTopics(space.clone()), None)
            .await
            .unwrap();
        let (_, first, scored) = ranking_taste(&library, &subject, &opts).await.unwrap();
        let first = first.profile.unwrap();
        assert_eq!(first.axes.len(), 2);
        assert!(first.axes.iter().all(|axis| axis.importance == 1.0));
        assert_eq!(scored.ranking_policy, RANKING_POLICY_VERSION);
        assert_eq!(
            ScoringContext {
                inputs: None,
                ..scored.clone()
            },
            ScoringContext::of(Some(TasteRevision::new(1)), &Default::default())
        );
        assert_eq!(
            scored.inputs,
            Some(library.taste_input_fence(&subject).await.unwrap())
        );

        // "More" on one axis changes that axis alone. The stored profile
        // is the same one.
        let ids: Vec<bookclerk_library::TasteAxisId> = first
            .axes
            .iter()
            .map(|axis| bookclerk_library::TasteAxisId::parse(&axis.id).unwrap())
            .collect();
        library
            .set_taste_axis_choice(
                &subject,
                &ids[1],
                bookclerk_library::TasteAxisChange {
                    importance: Some(bookclerk_library::TasteImportance::More),
                    ..Default::default()
                },
                &ids,
            )
            .await
            .unwrap();
        let (_, weighed, chosen) = ranking_taste(&library, &subject, &opts).await.unwrap();
        let weighed = weighed.profile.unwrap();
        // The same profile, published again (a choice moves the subject's
        // input revision) and scored by other choices.
        assert!(chosen.profile_revision > scored.profile_revision);
        assert_ne!(chosen.choices_revision, scored.choices_revision);
        assert_ne!(chosen.inputs, scored.inputs);
        assert_eq!(weighed.revision, first.revision);
        assert_eq!(weighed.axes[1].importance, 1.5);
        assert_eq!(weighed.axes[0].importance, 1.0);
        assert_eq!(weighed.axes[0].pull(), first.axes[0].pull());
        assert!(weighed.axes[1].pull() > first.axes[1].pull());
        let stored = crate::taste_profile::stored_profile(&library, &subject)
            .await
            .unwrap()
            .unwrap()
            .profile
            .unwrap();
        assert!(stored.axes.iter().all(|axis| axis.importance == 1.0));

        // A work left out: the fresh taste is older than the change, so
        // the ranking builds it again without the work.
        let gone = first.axes[0].members[0].work_id.clone();
        library
            .set_taste_exclusion(
                &subject,
                &bookclerk_library::TasteWorkId::parse(&gone).unwrap(),
                true,
            )
            .await
            .unwrap();
        let (_, rebuilt, again) = ranking_taste(&library, &subject, &opts).await.unwrap();
        let rebuilt = rebuilt.profile.unwrap();
        assert_ne!(rebuilt.revision, first.revision);
        // Another stored taste, the same axis choices.
        assert_eq!(
            again.profile_revision,
            chosen.profile_revision.map(|revision| revision + 1)
        );
        assert_eq!(again.choices_revision, chosen.choices_revision);
        let works: Vec<&str> = rebuilt
            .axes
            .iter()
            .flat_map(|axis| &axis.members)
            .chain(&rebuilt.unplaced)
            .map(|member| member.work_id.as_str())
            .collect();
        assert_eq!(works.len(), 5);
        assert!(!works.contains(&gone.as_str()));
        // The axis kept its id, and so the person's choice for it.
        assert!(rebuilt
            .axes
            .iter()
            .any(|axis| axis.id == ids[1].as_str() && axis.importance == 1.5));
    }

    /// Choosing a language moves the subject's input revision, so the next
    /// ranking builds the taste again in it; choosing none goes back to
    /// what their books say.
    #[tokio::test]
    async fn a_ranking_follows_the_chosen_language() {
        use crate::recommend::ShelfLanguages;
        let library = bookclerk_db_testkit_store::sqlite::open_store_memory()
            .await
            .unwrap();
        let subject = DiscoverSubject::Operator;
        let opts = RecommendOptions::default();
        let english = ShelfLanguages::of_preference(Some("en")).unwrap();
        for (choice, expected) in [
            (None, english.clone()),
            (
                Some("es"),
                ShelfLanguages::of_preference(Some("es")).unwrap(),
            ),
            (Some("__all__"), ShelfLanguages::Every),
            (None, english),
        ] {
            library
                .edit_user_preferences(
                    &subject.key(),
                    None,
                    &bookclerk_library::UserPreferencesEdit {
                        discover_language: Some(choice.map(str::to_string)),
                        ..Default::default()
                    },
                )
                .await
                .unwrap();
            let (_, taste, _) = ranking_taste(&library, &subject, &opts).await.unwrap();
            assert_eq!(taste.languages, expected, "{choice:?}");
        }
    }

    /// The digest of what a build of `taste` consumes.
    async fn digest_of(
        library: &LibraryStore,
        subject: &DiscoverSubject,
        taste: &SubjectTaste,
        opts: &RecommendOptions,
    ) -> TasteInputDigest {
        BuildInputs::read(library, subject, taste, opts)
            .await
            .unwrap()
            .digest
    }

    #[tokio::test]
    async fn a_taste_whose_inputs_changed_while_it_was_built_is_not_published() {
        let library = bookclerk_db_testkit_store::sqlite::open_store_memory()
            .await
            .unwrap();
        library
            .upsert_account("audible", "acct", "us", Some("Main"), true, "audible")
            .await
            .unwrap();
        for (at, (title, genre)) in [
            ("Dragon Hoard", "Fantasy"),
            ("Dragon Flight", "Fantasy"),
            ("The Ledger", "Business"),
            ("Ledger Lines", "Business"),
        ]
        .iter()
        .enumerate()
        {
            let mut book =
                bookclerk_library::NewBook::minimal(format!("B00000{at}"), "acct", "us", *title);
            book.categories = Some((*genre).into());
            library.upsert_book(&book).await.unwrap();
        }
        let space = bookclerk_library::VectorSpace {
            model: "@embedder/topics".into(),
            revision: "r1".into(),
            packs: String::new(),
        };
        let subject = DiscoverSubject::Operator;
        let opts = RecommendOptions {
            vectors: crate::embed::VectorSource::new(space.clone(), None),
            ..RecommendOptions::default()
        };
        crate::embed::embed_dirty_works(&library, &mut ThreeTopics(space.clone()), None)
            .await
            .unwrap();
        let active = || async { library.get_discover_taste(&subject).await.unwrap().unwrap() };

        // The same library read twice is the same inputs, and a build of
        // them is published with their digest.
        let fenced = FencedTaste::load(&library, &subject, &opts).await.unwrap();
        let taste = fenced.taste.clone();
        let read = digest_of(&library, &subject, &taste, &opts).await;
        let again = load_subject_taste(&library, &subject, &opts).await.unwrap();
        assert_eq!(digest_of(&library, &subject, &again, &opts).await, read);
        let first = publish_taste(&library, &subject, &fenced, &opts)
            .await
            .unwrap()
            .unwrap()
            .0;
        assert_eq!(first.profile.as_ref().unwrap().axes.len(), 2);
        let stored = active().await;
        assert_eq!(stored.input_digest.as_ref(), Some(&read));
        // It is stamped with the input revisions it was activated at.
        assert_eq!(
            stored.input_fence,
            Some(library.taste_input_fence(&subject).await.unwrap())
        );

        // A work is left out after a build read the library and before it
        // publishes: the build is withdrawn and the stored taste stays.
        let hoard = taste
            .books
            .iter()
            .find(|book| book.title == "Dragon Hoard")
            .unwrap()
            .work_id
            .clone();
        library
            .set_taste_exclusion(
                &subject,
                &bookclerk_library::TasteWorkId::parse(&hoard).unwrap(),
                true,
            )
            .await
            .unwrap();
        assert!(publish_taste(&library, &subject, &fenced, &opts)
            .await
            .unwrap()
            .is_none());
        assert_eq!(active().await, stored);
        // The store builds it again from what is there now.
        let (loaded, rebuilt, revision) = store_taste(&library, &subject, fenced.clone(), &opts)
            .await
            .unwrap();
        assert!(loaded.books.iter().all(|book| book.work_id != hoard));
        let in_profile = |work: &str| {
            let profile = rebuilt.profile.as_ref().unwrap();
            profile
                .axes
                .iter()
                .flat_map(|axis| &axis.members)
                .chain(&profile.unplaced)
                .any(|member| member.work_id == work)
        };
        assert!(!in_profile(&hoard));
        let now = active().await;
        assert_eq!(now.revision.get(), stored.revision.get() + 1);
        assert_eq!(revision, now.revision);
        assert_ne!(now.input_digest, stored.input_digest);

        // A seed work embedded again is another input: a build that began
        // before it would be withdrawn, and one after it publishes.
        let fenced = FencedTaste::load(&library, &subject, &opts).await.unwrap();
        let fresh = fenced.taste.clone();
        let ledger = fresh
            .books
            .iter()
            .find(|book| book.title == "The Ledger")
            .unwrap()
            .work_id
            .clone();
        let before = digest_of(&library, &subject, &fresh, &opts).await;
        assert_eq!(Some(&before), now.input_digest.as_ref());
        let vector: Vec<u8> = [0.8_f32, 0.1, 0.5, 0.1]
            .iter()
            .flat_map(|x| x.to_le_bytes())
            .collect();
        library
            .put_vectors(
                bookclerk_library::VECTOR_KIND_WORK,
                &space,
                4,
                &[bookclerk_library::NewVector {
                    target_id: &ledger,
                    vector: &vector,
                    text_hash: "another text",
                }],
            )
            .await
            .unwrap();
        let after = digest_of(&library, &subject, &fresh, &opts).await;
        assert_ne!(after, before);
        // A build that reads the vector after it is published with it,
        // though its taste was loaded before: the revisions moved, the
        // inputs were read again and they are what it was built from.
        assert!(publish_taste(&library, &subject, &fenced, &opts)
            .await
            .unwrap()
            .is_some());
        assert_eq!(active().await.input_digest, Some(after));
    }

    /// A library of four books a member finished, embedded in a model's
    /// space: the store, the member, the options and each book's work,
    /// the first book's holding last.
    async fn finished_shelf() -> (
        LibraryStore,
        bookclerk_library::UserRecord,
        RecommendOptions,
        Vec<String>,
    ) {
        let library = bookclerk_db_testkit_store::sqlite::open_store_memory()
            .await
            .unwrap();
        library
            .upsert_account("audible", "acct", "us", Some("Main"), true, "audible")
            .await
            .unwrap();
        let reader = library
            .create_user(bookclerk_library::UserRole::Member, Some("Reader"), None)
            .await
            .unwrap();
        let mut works = Vec::new();
        let mut first_holding = String::new();
        for (at, (title, genre)) in [
            ("Dragon Hoard", "Fantasy"),
            ("Dragon Flight", "Fantasy"),
            ("The Ledger", "Business"),
            ("Ledger Lines", "Business"),
        ]
        .iter()
        .enumerate()
        {
            let book = library
                .upsert_book(&shelf_book(at, title, genre))
                .await
                .unwrap();
            if at == 0 {
                first_holding.clone_from(&book.holding_id);
            }
            let work = work_of(&library, &book.holding_id).await;
            library
                .set_user_title_state(
                    reader.id,
                    &work,
                    &bookclerk_library::UserBookFields {
                        is_finished: Some(true),
                        ..Default::default()
                    },
                )
                .await
                .unwrap();
            works.push(work);
        }
        works.push(first_holding);
        let space = bookclerk_library::VectorSpace {
            model: "@embedder/topics".into(),
            revision: "r1".into(),
            packs: String::new(),
        };
        let opts = RecommendOptions {
            vectors: crate::embed::VectorSource::new(space.clone(), None),
            ..RecommendOptions::default()
        };
        crate::embed::embed_dirty_works(&library, &mut ThreeTopics(space), None)
            .await
            .unwrap();
        (library, reader, opts, works)
    }

    /// Book `at` of [`finished_shelf`].
    fn shelf_book(at: usize, title: &str, genre: &str) -> bookclerk_library::NewBook {
        let mut book =
            bookclerk_library::NewBook::minimal(format!("B00000{at}"), "acct", "us", title);
        book.categories = Some(genre.into());
        book.authors = Some("Ann Author".into());
        book.narrators = Some("Ned Narrator".into());
        book
    }

    /// Fills in the description of the work of `holding`, as an enricher
    /// does.
    async fn describe(library: &LibraryStore, holding: &str, description: &str) {
        let edition = library.edition_of_holding(holding).await.unwrap().unwrap();
        library
            .enrich_edition(
                &edition,
                &bookclerk_library::EditionEnrichment {
                    asin: None,
                    description: Some(description.into()),
                    subjects: None,
                    categories: None,
                    cover_url: None,
                    language: None,
                    source: "test".into(),
                    confidence: 1.0,
                    work_vouched: None,
                },
            )
            .await
            .unwrap();
    }

    /// A low rating by `user` for `work`.
    async fn rate_low(library: &LibraryStore, user: i64, work: &str) {
        library
            .set_user_title_state(
                user,
                work,
                &bookclerk_library::UserBookFields {
                    rating_overall: Some(1.0),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
    }

    /// An open wish for `title`, by nobody in particular.
    async fn wish_for(library: &LibraryStore, title: &str, asin: &str) {
        library
            .create_title_request(&bookclerk_library::NewTitleRequest {
                uuid: None,
                identity_id: None,
                title: title.into(),
                authors: None,
                asin: Some(asin.into()),
                isbn: None,
                notes: None,
                status: RequestStatus::Open,
                resolved_edition_id: None,
                cover_url: None,
            })
            .await
            .unwrap();
    }

    /// The decisions a person or an administrator can make while a taste
    /// is being built, each of which changes what the taste is built
    /// from.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Decision {
        /// The person leaves a work out of their taste.
        LeaveOut,
        /// The person rates a book low.
        RateLow,
        /// An administrator hides a kind of book from the person.
        Hide,
        /// The person turns the library's books off, having left their
        /// own out before (a prior opt-out).
        LibraryOff,
    }

    impl Decision {
        /// Makes the decision for `reader` in `library`.
        async fn make(
            self,
            library: &LibraryStore,
            reader: i64,
            subject: &DiscoverSubject,
            works: &[String],
        ) {
            use bookclerk_control_plane::{
                set_patron_scope, PatronScope, RuleEffect, ScopeField, ScopeRule,
            };
            match self {
                Self::LeaveOut => {
                    library
                        .set_taste_exclusion(
                            subject,
                            &bookclerk_library::TasteWorkId::parse(&works[0]).unwrap(),
                            true,
                        )
                        .await
                        .unwrap();
                }
                Self::RateLow => rate_low(library, reader, &works[0]).await,
                Self::Hide => {
                    set_patron_scope(
                        library,
                        reader,
                        Some(PatronScope {
                            rules: vec![ScopeRule {
                                field: ScopeField::Genre,
                                value: "Fantasy".into(),
                                effect: RuleEffect::Exclude,
                            }],
                            explicit: Default::default(),
                        }),
                    )
                    .await
                    .unwrap();
                }
                Self::LibraryOff => {
                    library
                        .set_taste_library_prior(subject, bookclerk_library::LibraryPrior::Off)
                        .await
                        .unwrap();
                }
            }
        }
    }

    /// The window the digest alone left open: a decision made after the
    /// inputs were read again and found unchanged, and before the
    /// generation is activated. The activating statement sees the moved
    /// revision and changes nothing, the inputs are read once more and
    /// are no longer what was built from, the last good taste stays the
    /// active one, and the next ranking builds a taste that has the
    /// decision in it.
    #[tokio::test]
    async fn a_decision_after_the_digest_was_verified_is_not_published_over() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        for decision in [
            Decision::LeaveOut,
            Decision::RateLow,
            Decision::Hide,
            Decision::LibraryOff,
        ] {
            let (library, reader, opts, works) = finished_shelf().await;
            let reader = if decision == Decision::LibraryOff {
                // Someone with nothing of their own, for whom the
                // library's books stand in until they turn that off.
                library
                    .create_user(bookclerk_library::UserRole::Member, Some("New"), None)
                    .await
                    .unwrap()
            } else {
                reader
            };
            let subject = DiscoverSubject::User(reader.id);
            let (_, _, first) = ranking_taste(&library, &subject, &opts).await.unwrap();
            let good = library.get_discover_taste(&subject).await.unwrap().unwrap();

            // A build starts, reads its inputs and stages its generation.
            let fenced = FencedTaste::load(&library, &subject, &opts).await.unwrap();
            let inputs = BuildInputs::read(&library, &subject, &fenced.taste, &opts)
                .await
                .unwrap();
            let mut stored = inputs.stored;
            let json = stored.encode(usize::MAX).unwrap();
            // A vector lands meanwhile, so the store reads the inputs
            // again before it activates.
            library
                .put_vectors(
                    bookclerk_library::VECTOR_KIND_WORK,
                    &opts.vectors.space,
                    4,
                    &[bookclerk_library::NewVector {
                        target_id: "another-work",
                        vector: &[0; 16],
                        text_hash: "t",
                    }],
                )
                .await
                .unwrap();
            let verified = AtomicUsize::new(0);
            let published = library
                .publish_discover_taste(
                    &subject,
                    TasteBase::of(Some(&good)),
                    TastePublication {
                        taste_json: &json,
                        profile_json: None,
                        scope: fenced.taste.scope,
                        built_from: inputs.digest.clone(),
                        built_at: fenced.read_at,
                    },
                    || async {
                        let now = load_subject_taste(&library, &subject, &opts).await.unwrap();
                        let digest = digest_of(&library, &subject, &now, &opts).await;
                        // Verified. Then, before activation, the decision.
                        if verified.fetch_add(1, Ordering::SeqCst) == 0 {
                            assert_eq!(digest, inputs.digest, "{decision:?}");
                            decision.make(&library, reader.id, &subject, &works).await;
                        }
                        Ok(digest)
                    },
                )
                .await
                .unwrap();
            assert_eq!(published, TastePublished::InputsChanged, "{decision:?}");
            assert_eq!(verified.load(Ordering::SeqCst), 2, "{decision:?}");
            // The last good generation is still the active one.
            assert_eq!(
                library.get_discover_taste(&subject).await.unwrap().unwrap(),
                good,
                "{decision:?}"
            );

            // The next ranking does not take it for fresh.
            let (_, rebuilt, second) = ranking_taste(&library, &subject, &opts).await.unwrap();
            assert_eq!(
                second.profile_revision,
                first.profile_revision.map(|revision| revision + 1),
                "{decision:?}"
            );
            match decision {
                Decision::LeaveOut | Decision::RateLow => {
                    assert!(
                        !rebuilt.scores.seed_work_ids.contains(&works[0]),
                        "{decision:?}"
                    );
                }
                Decision::Hide => {
                    for work in &works[..2] {
                        assert!(!rebuilt.scores.seed_work_ids.contains(work), "{decision:?}");
                    }
                }
                Decision::LibraryOff => {
                    assert!(rebuilt.scores.seed_work_ids.is_empty(), "{decision:?}");
                }
            }
        }
    }

    /// Freshness follows the input revisions and no clock: a ranking
    /// reads the stored taste while nothing it was built from changed,
    /// and builds it again after each kind of change, however little
    /// time passed.
    #[tokio::test]
    async fn a_ranking_reuses_the_taste_until_an_input_revision_moves() {
        let (library, reader, opts, works) = finished_shelf().await;
        let subject = DiscoverSubject::User(reader.id);
        let revision = || async {
            ranking_taste(&library, &subject, &opts)
                .await
                .unwrap()
                .2
                .profile_revision
                .unwrap()
        };
        let mut expected = revision().await;
        assert_eq!(revision().await, expected, "nothing changed");

        // A decision of the person's.
        Decision::LeaveOut
            .make(&library, reader.id, &subject, &works)
            .await;
        expected += 1;
        assert_eq!(revision().await, expected, "a work left out");
        assert_eq!(revision().await, expected);
        // Evidence.
        rate_low(&library, reader.id, &works[1]).await;
        expected += 1;
        assert_eq!(revision().await, expected, "a rating");
        wish_for(&library, "Dragon Rider", "B0WISH0001").await;
        expected += 1;
        assert_eq!(revision().await, expected, "a wish");
        // What they may see.
        Decision::Hide
            .make(&library, reader.id, &subject, &works)
            .await;
        expected += 1;
        assert_eq!(revision().await, expected, "a scope");
        // The catalog: a book's metadata filled in, and a vector.
        describe(&library, &works[4], "A dragon counts its gold.").await;
        expected += 1;
        assert_eq!(revision().await, expected, "metadata filled in");
        library
            .put_vectors(
                bookclerk_library::VECTOR_KIND_WORK,
                &opts.vectors.space,
                4,
                &[bookclerk_library::NewVector {
                    target_id: "another-work",
                    vector: &[0; 16],
                    text_hash: "t",
                }],
            )
            .await
            .unwrap();
        expected += 1;
        assert_eq!(revision().await, expected, "a vector");
        assert_eq!(revision().await, expected);
        // Another person's choice is no input of theirs.
        library
            .set_taste_exclusion(
                &DiscoverSubject::Operator,
                &bookclerk_library::TasteWorkId::parse(&works[3]).unwrap(),
                true,
            )
            .await
            .unwrap();
        assert_eq!(revision().await, expected, "someone else's choice");
        // The taste records the revisions it was activated at.
        assert_eq!(
            library
                .get_discover_taste(&subject)
                .await
                .unwrap()
                .unwrap()
                .input_fence,
            Some(library.taste_input_fence(&subject).await.unwrap())
        );
    }

    /// A stored feed is told current, outdated or withheld from what it
    /// recorded, on every read and with no event: after each kind of
    /// change it is seen as ranked before it, a change to what the person
    /// may see withholds it, and a ranking makes it current again.
    #[tokio::test]
    async fn a_feed_ranked_before_a_change_is_seen_as_such() {
        let (library, reader, opts, works) = finished_shelf().await;
        let subject = DiscoverSubject::User(reader.id);
        let registry = SourceRegistry::new();
        let standing = || async {
            let feed = stored_subject_feed_state(&library, &subject)
                .await
                .unwrap()
                .unwrap();
            feed_standing(&library, &subject, &feed).await.unwrap()
        };
        let rank = || async {
            let report = rank_subject_feed(&library, &registry, &subject, &opts)
                .await
                .unwrap();
            assert!(report.stored);
        };
        rank().await;
        assert_eq!(standing().await, FeedStanding::Current);

        // A choice, a rating, a wish and how much an axis counts.
        Decision::LeaveOut
            .make(&library, reader.id, &subject, &works)
            .await;
        assert_eq!(standing().await, FeedStanding::Outdated, "a work left out");
        rank().await;
        assert_eq!(standing().await, FeedStanding::Current);
        rate_low(&library, reader.id, &works[1]).await;
        assert_eq!(standing().await, FeedStanding::Outdated, "a rating");
        rank().await;
        wish_for(&library, "Dragon Rider", "B0WISH0001").await;
        assert_eq!(standing().await, FeedStanding::Outdated, "a wish");
        rank().await;
        let axis = bookclerk_library::TasteAxisId::parse("ax_dragons").unwrap();
        library
            .set_taste_axis_choice(
                &subject,
                &axis,
                bookclerk_library::TasteAxisChange {
                    importance: Some(bookclerk_library::TasteImportance::Less),
                    ..Default::default()
                },
                std::slice::from_ref(&axis),
            )
            .await
            .unwrap();
        assert_eq!(standing().await, FeedStanding::Outdated, "an importance");
        rank().await;
        assert_eq!(standing().await, FeedStanding::Current);

        // What they may see: the feed is not shown until it is ranked
        // again, whatever it holds.
        Decision::Hide
            .make(&library, reader.id, &subject, &works)
            .await;
        assert_eq!(standing().await, FeedStanding::Withheld, "a scope");
        rank().await;
        assert_eq!(standing().await, FeedStanding::Current);

        // The catalog moving does not outdate a feed by itself; the taste
        // built again from it does.
        describe(&library, &works[4], "A dragon counts its gold.").await;
        assert_eq!(standing().await, FeedStanding::Current, "metadata");
        refresh_subject_taste(&library, &subject, &opts)
            .await
            .unwrap();
        assert_eq!(standing().await, FeedStanding::Outdated, "a newer taste");
        rank().await;
        assert_eq!(standing().await, FeedStanding::Current);

        // Another release's policy, and a feed that says nothing of when
        // it was ranked.
        let feed = stored_subject_feed_state(&library, &subject)
            .await
            .unwrap()
            .unwrap();
        let scored = feed.scored.unwrap();
        let now = library.taste_input_fence(&subject).await.unwrap();
        let profile = library.discover_taste_revision(&subject).await.unwrap();
        assert_eq!(
            FeedStanding::of(Some(&scored), &now, profile),
            FeedStanding::Current
        );
        let earlier_policy = ScoringContext {
            ranking_policy: scored.ranking_policy + 1,
            ..scored.clone()
        };
        assert_eq!(
            FeedStanding::of(Some(&earlier_policy), &now, profile),
            FeedStanding::Outdated
        );
        assert_eq!(
            FeedStanding::of(Some(&scored), &now, None),
            FeedStanding::Outdated,
            "the taste is gone"
        );
        let undated = ScoringContext {
            inputs: None,
            ..scored
        };
        assert_eq!(
            FeedStanding::of(Some(&undated), &now, profile),
            FeedStanding::Withheld
        );
        assert_eq!(
            FeedStanding::of(None, &now, profile),
            FeedStanding::Withheld
        );
    }

    /// A ranking that started before a change and finishes after the
    /// ranking that followed the change does not store its feed over the
    /// newer one, whichever change it was.
    #[tokio::test]
    async fn an_older_ranking_that_finishes_last_stores_nothing() {
        let (library, reader, opts, works) = finished_shelf().await;
        let subject = DiscoverSubject::User(reader.id);
        let registry = SourceRegistry::new();
        for (step, decision) in [Decision::LeaveOut, Decision::RateLow, Decision::Hide]
            .into_iter()
            .enumerate()
        {
            // The older ranking reads its taste and context.
            let (scope, _, older) = ranking_taste(&library, &subject, &opts).await.unwrap();
            // The change, and the ranking that follows it, stored.
            match decision {
                Decision::RateLow => rate_low(&library, reader.id, &works[step + 1]).await,
                Decision::LeaveOut | Decision::Hide | Decision::LibraryOff => {
                    decision.make(&library, reader.id, &subject, &works).await;
                }
            }
            let report = rank_subject_feed(&library, &registry, &subject, &opts)
                .await
                .unwrap();
            assert!(report.stored, "step {step}");
            let newer = library.get_discover_feed(&subject).await.unwrap().unwrap();
            // The older one finishes last.
            let stored = library
                .put_discover_feed_if_current(
                    &subject,
                    "{\"older\":true}",
                    scope,
                    None,
                    &older.guard().unwrap(),
                    true,
                )
                .await
                .unwrap();
            assert!(!stored, "step {step}");
            let kept = library.get_discover_feed(&subject).await.unwrap().unwrap();
            assert_eq!(kept.feed_json, newer.feed_json, "step {step}");
            let feed = stored_subject_feed_state(&library, &subject)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(
                feed_standing(&library, &subject, &feed).await.unwrap(),
                FeedStanding::Current,
                "step {step}"
            );
        }
    }

    /// The digest names everything a build consumes: who narrates and who
    /// wrote a seed work, its series, what naming reads of it and what
    /// the stores are asked about for a wish, beside the seeds and their
    /// vectors.
    #[tokio::test]
    async fn the_input_digest_covers_what_a_build_consumes() {
        let (library, reader, opts, works) = finished_shelf().await;
        let subject = DiscoverSubject::User(reader.id);
        let digest = || async {
            let taste = load_subject_taste(&library, &subject, &opts).await.unwrap();
            digest_of(&library, &subject, &taste, &opts).await
        };
        let mut seen = vec![digest().await];
        assert_eq!(digest().await, seen[0], "the same library, the same digest");
        let mut changed = |digest: TasteInputDigest, what: &str| {
            assert!(!seen.contains(&digest), "{what} is not in the digest");
            seen.push(digest);
        };

        // A correction to who narrates, who wrote or which series a
        // seed work is of moves no vector and no seed weight.
        let taste = load_subject_taste(&library, &subject, &opts).await.unwrap();
        let mut corrected = taste.clone();
        corrected.books[0].narrators = Some("Nora Narrator".into());
        changed(
            digest_of(&library, &subject, &corrected, &opts).await,
            "a narrator",
        );
        let mut corrected = taste.clone();
        corrected.books[0].authors = Some("Avery Author".into());
        changed(
            digest_of(&library, &subject, &corrected, &opts).await,
            "an author",
        );
        let mut corrected = taste.clone();
        corrected.books[0].series = Some("Hoard Saga".into());
        changed(
            digest_of(&library, &subject, &corrected, &opts).await,
            "a series",
        );
        let mut corrected = taste.clone();
        corrected.linked_sources.insert("libro".into());
        changed(
            digest_of(&library, &subject, &corrected, &opts).await,
            "a store account",
        );
        // What naming reads of a seed work, read with its vector.
        describe(&library, &works[4], "A dragon counts its gold.").await;
        changed(digest().await, "what naming reads");
        // What the stores are asked about for a wish.
        let taste = load_subject_taste(&library, &subject, &opts).await.unwrap();
        let mut wished = taste.clone();
        wished.wishlist.push(SeedTitle::from_wish(
            "Dragon Rider",
            None,
            Some("B0WISH0001".into()),
            None,
        ));
        changed(
            digest_of(&library, &subject, &wished, &opts).await,
            "a wish's store seed",
        );
        let mut wished = taste.clone();
        wished.wish_work_ids.push("w-wished".into());
        changed(
            digest_of(&library, &subject, &wished, &opts).await,
            "a wished work",
        );
    }

    #[tokio::test]
    async fn a_profile_is_measured_from_the_taste_not_the_candidates() {
        let library = bookclerk_db_testkit_store::sqlite::open_store_memory()
            .await
            .unwrap();
        library
            .upsert_account("audible", "acct", "us", Some("Main"), true, "audible")
            .await
            .unwrap();
        for (at, (title, genre)) in [
            ("Dragon Hoard", "Fantasy"),
            ("Dragon Flight", "Fantasy"),
            ("The Ledger", "Business"),
            ("Ledger Lines", "Business"),
        ]
        .iter()
        .enumerate()
        {
            let mut book =
                bookclerk_library::NewBook::minimal(format!("B00000{at}"), "acct", "us", *title);
            book.categories = Some((*genre).into());
            library.upsert_book(&book).await.unwrap();
        }
        let space = bookclerk_library::VectorSpace {
            model: "@embedder/topics".into(),
            revision: "r1".into(),
            packs: String::new(),
        };
        let subject = DiscoverSubject::Operator;
        // A node that reads the space and has no model of its own.
        let reading = RecommendOptions {
            vectors: crate::embed::VectorSource::new(space.clone(), None),
            ..RecommendOptions::default()
        };
        crate::embed::embed_dirty_works(&library, &mut ThreeTopics(space.clone()), None)
            .await
            .unwrap();

        // The axes are measured from the person's own books: each ends
        // where the other interest's books sit, and no node embeds
        // anything to build them.
        let (_, first, _) = ranking_taste(&library, &subject, &reading).await.unwrap();
        let calibrated = first.profile.unwrap();
        assert_eq!(calibrated.axes.len(), 2);
        assert!(!calibrated.has_background());
        for axis in &calibrated.axes {
            assert!(axis.calibration.reference.is_none());
            assert!(axis.far < axis.near - 0.02, "{axis:?}");
        }
        // A node with the model reads the same taste as it is.
        let embedding = RecommendOptions {
            vectors: crate::embed::VectorSource::new(
                space.clone(),
                Some(Box::new(ThreeTopics(space.clone()))),
            ),
            ..RecommendOptions::default()
        };
        let (_, second, _) = ranking_taste(&library, &subject, &embedding).await.unwrap();
        assert_eq!(second.profile.unwrap(), calibrated);
        // And building it stored no text's vector.
        let texts = library
            .prune_text_vectors(Utc::now() + chrono::Duration::days(1))
            .await
            .unwrap();
        assert_eq!(texts, 0);

        // Now it serves both nodes as it is, and candidates coming, being
        // embedded and going do not touch it.
        let products: Vec<String> = (0..16).map(|at| format!("p{at}")).collect();
        let products: Vec<&str> = products.iter().map(String::as_str).collect();
        let pooled = pooled_titles(&library, "shop", &products).await;
        let rows: Vec<CandidateRef> = pooled
            .iter()
            .map(|p| CandidateRef {
                listing_id: p.listing_id.clone(),
                origin: String::new(),
                seed_title: None,
                seed_categories: None,
                starter_genre: None,
            })
            .collect();
        library
            .replace_discover_candidates(
                &subject,
                CandidateStore::standalone("shop"),
                SeedScope::Household,
                &rows,
            )
            .await
            .unwrap();
        rank_subject_feed(&library, &SourceRegistry::new(), &subject, &embedding)
            .await
            .unwrap();
        let after = crate::taste_profile::stored_profile(&library, &subject)
            .await
            .unwrap()
            .unwrap()
            .profile
            .unwrap();
        assert_eq!(after, calibrated);
        library
            .replace_discover_candidates(
                &subject,
                CandidateStore::standalone("shop"),
                SeedScope::Household,
                &rows[..3],
            )
            .await
            .unwrap();
        rank_subject_feed(&library, &SourceRegistry::new(), &subject, &reading)
            .await
            .unwrap();
        let (_, kept, _) = ranking_taste(&library, &subject, &reading).await.unwrap();
        assert_eq!(kept.profile.unwrap(), calibrated);
        // Storing the taste again from the same books is the same
        // revision: nothing it is made of has changed.
        refresh_subject_taste(&library, &subject, &embedding)
            .await
            .unwrap();
        let (_, same, _) = ranking_taste(&library, &subject, &embedding).await.unwrap();
        assert_eq!(same.profile.unwrap().revision, calibrated.revision);
    }

    #[tokio::test]
    async fn a_stored_taste_groups_books_and_wishes_into_axes() {
        let library = bookclerk_db_testkit_store::sqlite::open_store_memory()
            .await
            .unwrap();
        library
            .upsert_account("audible", "acct", "us", Some("Main"), true, "audible")
            .await
            .unwrap();
        let reader = library
            .create_user(bookclerk_library::UserRole::Member, Some("Reader"), None)
            .await
            .unwrap();
        let shelf = [
            ("Dragon Hoard", "Fantasy"),
            ("Dragon Flight", "Fantasy"),
            ("The Ledger", "Business"),
            ("Ledger Lines", "Business"),
            ("A Garden Year", "Gardening"),
            ("Garden Beds", "Gardening"),
        ];
        for (at, (title, genre)) in shelf.iter().enumerate() {
            let mut book =
                bookclerk_library::NewBook::minimal(format!("B00000{at}"), "acct", "us", *title);
            book.categories = Some((*genre).into());
            let book = library.upsert_book(&book).await.unwrap();
            let work = work_of(&library, &book.holding_id).await;
            library
                .set_user_title_state(
                    reader.id,
                    &work,
                    &bookclerk_library::UserBookFields {
                        is_finished: Some(true),
                        ..Default::default()
                    },
                )
                .await
                .unwrap();
        }
        let wish = library
            .create_title_request(&bookclerk_library::NewTitleRequest {
                uuid: None,
                identity_id: None,
                title: "Dragon Rider".into(),
                authors: None,
                asin: Some("B0WISH0001".into()),
                isbn: None,
                notes: None,
                status: RequestStatus::Open,
                resolved_edition_id: None,
                cover_url: None,
            })
            .await
            .unwrap();
        // The store's record of the wished book: a wish nothing is known
        // of beyond its title would be left out of the grouping.
        library
            .upsert_title_request_sources(
                wish.id,
                &[bookclerk_library::NewTitleRequestSource {
                    source: "audible".into(),
                    product_id: "B0WISH0001".into(),
                    categories: Some("Fantasy".into()),
                    ..Default::default()
                }],
            )
            .await
            .unwrap();
        let space = bookclerk_library::VectorSpace {
            model: "@embedder/topics".into(),
            revision: "r1".into(),
            packs: String::new(),
        };
        let subject = DiscoverSubject::Operator;
        let opts = RecommendOptions {
            vectors: crate::embed::VectorSource::new(space.clone(), None),
            ..RecommendOptions::default()
        };

        // Before the model has embedded the library there is nothing to
        // group; the taste is stored with a profile that has no axes and
        // says no seed work had a vector.
        let stored = |library: &LibraryStore| {
            let library = library.clone();
            let subject = subject.clone();
            async move {
                crate::taste_profile::stored_profile(&library, &subject)
                    .await
                    .unwrap()
                    .unwrap()
                    .profile
            }
        };
        refresh_subject_taste(&library, &subject, &opts)
            .await
            .unwrap();
        let before = stored(&library).await.unwrap();
        assert!(before.axes.is_empty());
        assert_eq!((before.seeds.wanted, before.seeds.with_vector), (7, 0));
        assert!(!before.is_settled());

        crate::embed::embed_dirty_works(&library, &mut ThreeTopics(space.clone()), None)
            .await
            .unwrap();
        // That taste is fresh, but its axes were looked for while no seed
        // work had a vector: the first ranking after the library is
        // embedded builds them, with no new fetch.
        let (_, rebuilt, _) = ranking_taste(&library, &subject, &opts).await.unwrap();
        let rebuilt = rebuilt.profile.unwrap();
        assert_eq!(rebuilt.axes.len(), 3, "{:?}", rebuilt.axes);
        assert!(rebuilt.is_settled());
        refresh_subject_taste(&library, &subject, &opts)
            .await
            .unwrap();
        let profile = stored(&library).await.unwrap();
        assert_eq!(profile, rebuilt, "the same works make the same profile");
        let names: Vec<&str> = profile.axes.iter().map(|a| a.name.as_str()).collect();
        // Each finished book weighs 3.5 (finished and held); the wish adds
        // 1.5 to the dragons, so they come first.
        assert_eq!(names[0], "Fantasy");
        let mut rest = names[1..].to_vec();
        rest.sort_unstable();
        assert_eq!(rest, ["Business", "Gardening"]);
        let dragons = &profile.axes[0].members;
        assert_eq!(dragons.len(), 3, "two books and the wish: {dragons:?}");
        let wished = dragons.last().unwrap();
        assert_eq!(wished.work_id, wish.work_id);
        assert!((wished.weight - crate::taste_axes::WISH_SEED_WEIGHT).abs() < 1e-9);
        assert!(
            dragons[0].weight > wished.weight,
            "a finish outweighs a wish"
        );
        // Each work says what it is evidence of.
        use crate::taste_profile::Evidence;
        assert_eq!(wished.evidence, [Evidence::Wished]);
        assert_eq!(dragons[0].evidence, [Evidence::Finished, Evidence::Held]);
        // The wish is a seed of the one centroid too.
        let (_, taste, _) = ranking_taste(&library, &subject, &opts).await.unwrap();
        assert!(taste.scores.seed_work_ids.contains(&wish.work_id));
        assert_eq!(taste.profile.as_ref(), Some(&profile));

        // The stand-in's vectors are not grouped: its taste has no profile.
        let stand_in = RecommendOptions::default();
        refresh_subject_taste(&library, &subject, &stand_in)
            .await
            .unwrap();
        assert_eq!(stored(&library).await, None);
        // A ranking with the model finds the fresh taste has no profile
        // in its space and builds it again, the same as before.
        let (_, again, _) = ranking_taste(&library, &subject, &opts).await.unwrap();
        assert_eq!(again.profile.as_ref(), Some(&profile));
        // The stand-in reads whatever is stored.
        let (_, kept, _) = ranking_taste(&library, &subject, &stand_in).await.unwrap();
        assert_eq!(kept.profile.as_ref(), Some(&profile));

        // A profile of another model's space is not this ranking's: it is
        // built again in the new space, where no work has a vector yet.
        let moved = RecommendOptions {
            vectors: crate::embed::VectorSource::new(
                bookclerk_library::VectorSpace {
                    revision: "r2".into(),
                    ..space.clone()
                },
                None,
            ),
            ..RecommendOptions::default()
        };
        let (_, other, _) = ranking_taste(&library, &subject, &moved).await.unwrap();
        let other = other.profile.unwrap();
        assert_eq!(other.space.revision, "r2");
        assert!(other.axes.is_empty());
        assert_ne!(other.revision, profile.revision);

        // Vectors an earlier release made from another text format sit in
        // the same space until the library is embedded again. They are
        // not this release's: the works count as not embedded yet, and
        // the profile is not built from them.
        let ids: Vec<String> = profile
            .axes
            .iter()
            .flat_map(|axis| axis.members.iter().map(|m| m.work_id.clone()))
            .collect();
        let old = library
            .vectors(bookclerk_library::VECTOR_KIND_WORK, &space, &ids)
            .await
            .unwrap();
        let rows: Vec<bookclerk_library::NewVector<'_>> = old
            .iter()
            .map(|(id, vector)| bookclerk_library::NewVector {
                target_id: id,
                vector,
                text_hash: "an earlier release's hash",
            })
            .collect();
        library
            .put_vectors(bookclerk_library::VECTOR_KIND_WORK, &space, 3, &rows)
            .await
            .unwrap();
        refresh_subject_taste(&library, &subject, &opts)
            .await
            .unwrap();
        let mixed = stored(&library).await.unwrap();
        assert!(mixed.axes.is_empty(), "{:?}", mixed.axes);
        assert_eq!(mixed.seeds.with_vector, 0);
        assert!(!mixed.is_settled());
        // The embed pass makes them again, and the axes come back with
        // the ids they had.
        crate::embed::embed_dirty_works(&library, &mut ThreeTopics(space.clone()), None)
            .await
            .unwrap();
        let (_, back, _) = ranking_taste(&library, &subject, &opts).await.unwrap();
        assert_eq!(back.profile.as_ref(), Some(&profile));
    }

    #[tokio::test]
    async fn a_tag_on_a_seed_work_drops_its_shelf_under_the_same_scope() {
        use crate::recommend::Recommendation;
        use crate::shelves::DiscoverShelf;
        let (library, alice) = two_member_library().await;
        let subject = DiscoverSubject::User(alice.user_id.unwrap());
        let works: Vec<String> = library
            .taste_titles()
            .await
            .unwrap()
            .into_iter()
            .map(|title| title.work_id)
            .collect();
        library.refresh_library_works(&works).await.unwrap();
        let (seed, other) = (works[0].clone(), works[1].clone());
        let shelf = |id: &str, seeds: Vec<String>| DiscoverShelf {
            total: 0,
            id: id.into(),
            title: id.into(),
            subtitle: None,
            items: vec![Recommendation {
                title: format!("{id} card"),
                ..Recommendation::default()
            }],
            seeds,
        };
        let mut ranked = DiscoverFeed {
            shelves: vec![
                shelf("requests", Vec::new()),
                shelf("author:ann-author", vec![seed.clone()]),
                // Named from two works, one of which stays visible.
                shelf("genre:fantasy", vec![seed.clone(), other.clone()]),
                // Named from a wish for a book nobody holds.
                shelf("wish:unheld", vec!["work-nobody-holds".into()]),
            ],
            ..DiscoverFeed::default()
        };
        let json = encode_stored_feed(
            &mut ranked,
            &CandidatePool::default(),
            None,
            STORED_FEED_MAX_BYTES,
        )
        .unwrap();
        library
            .put_discover_feed(&subject, &json, SeedScope::Own, None)
            .await
            .unwrap();
        let scope = bookclerk_library::WorkScope {
            exclude: vec![(
                bookclerk_library::WorkFacet::Tag,
                bookclerk_library::facet_key("hidden"),
            )],
            ..bookclerk_library::WorkScope::default()
        };
        let read = || async {
            let mut feed =
                stored_subject_feed(&library, &subject, &[], &FeedWindow::Rows(usize::MAX), None)
                    .await
                    .unwrap()
                    .unwrap()
                    .feed;
            drop_hidden_seed_shelves(&library, &mut feed, &scope)
                .await
                .unwrap();
            feed.shelves
                .into_iter()
                .map(|shelf| shelf.id)
                .collect::<Vec<_>>()
        };
        let all = [
            "requests",
            "author:ann-author",
            "genre:fantasy",
            "wish:unheld",
        ];
        assert_eq!(read().await, all);
        // The seed work is tagged; the scope does not change.
        library
            .set_work_tags(&seed, &["hidden".to_string()])
            .await
            .unwrap();
        library.refresh_library_works(&works).await.unwrap();
        assert_eq!(
            read().await,
            ["requests", "genre:fantasy", "wish:unheld"],
            "only the heading named from the hidden work alone goes"
        );
        // Unscoped, the page reads the shelf as stored.
        let unscoped =
            stored_subject_feed(&library, &subject, &[], &FeedWindow::Rows(usize::MAX), None)
                .await
                .unwrap()
                .unwrap();
        assert_eq!(unscoped.feed.shelves.len(), all.len());
    }

    #[tokio::test]
    async fn a_ranking_whose_inputs_did_not_move_is_skipped() {
        let (library, alice) = two_member_library().await;
        let subject = DiscoverSubject::User(alice.user_id.unwrap());
        let mut registry = SourceRegistry::new();
        registry.register(std::sync::Arc::new(FakeStore {
            id: "up",
            instance: None,
            deals: Some(vec!["d1", "d2"]),
            calls: std::sync::Arc::default(),
            price_calls: std::sync::Arc::default(),
            related: false,
        }));
        let opts = RecommendOptions::default();
        fetch_subject_candidates(&library, &registry, &subject, &opts)
            .await
            .unwrap();
        let first = rank_subject_feed(&library, &registry, &subject, &opts)
            .await
            .unwrap();
        assert!(first.stored && first.changed && !first.skipped);
        let ranked_at = |library: &LibraryStore| {
            let library = library.clone();
            let subject = subject.clone();
            async move {
                stored_subject_feed_state(&library, &subject)
                    .await
                    .unwrap()
                    .unwrap()
                    .computed_at
            }
        };
        let at = ranked_at(&library).await;

        // Nothing it reads moved: nothing is ranked or written.
        let again = rank_subject_feed(&library, &registry, &subject, &opts)
            .await
            .unwrap();
        assert!(again.stored && again.skipped && !again.changed);
        assert_eq!(again.shelves, first.shelves);
        assert_eq!(ranked_at(&library).await, at);

        // The taste is published again unchanged: a new revision, so it
        // ranks again, and stores the same shelves under it without
        // announcing them.
        let row = library.get_discover_taste(&subject).await.unwrap().unwrap();
        library
            .put_discover_taste(&subject, &row.taste_json, None, row.seed_scope)
            .await
            .unwrap();
        let republished = rank_subject_feed(&library, &registry, &subject, &opts)
            .await
            .unwrap();
        assert!(republished.stored && !republished.skipped && !republished.changed);
        let stored = stored_subject_feed_state(&library, &subject)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            stored.scored.unwrap().profile_revision,
            library
                .discover_taste_revision(&subject)
                .await
                .unwrap()
                .map(TasteRevision::get)
        );

        // An option the ranking reads moved: it ranks again.
        let other = RecommendOptions {
            external_user_id: Some("someone".into()),
            ..opts.clone()
        };
        let moved = rank_subject_feed(&library, &registry, &subject, &other)
            .await
            .unwrap();
        assert!(moved.stored && !moved.skipped);
        let stored = stored_subject_feed_state(&library, &subject)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            stored.scored.unwrap().ranked_with,
            Some(crate::stored_feed::ranking_options_digest(&other))
        );
        let settled = rank_subject_feed(&library, &registry, &subject, &other)
            .await
            .unwrap();
        assert!(settled.skipped);

        // Another recording of a shown work is held now: no card id moved,
        // but the work did, so it ranks again.
        let held_work = library
            .work_for(&bookclerk_library::TitleQuery {
                title: "Alice Book",
                authors: Some("Ann Author"),
                asin: None,
                isbn: Some("9780000000001"),
                series: None,
                series_index: None,
            })
            .await
            .unwrap()
            .expect("the held book's work");
        let stored = stored_subject_feed_state(&library, &subject)
            .await
            .unwrap()
            .unwrap();
        assert!(
            ranked_from_current_inputs(&library, &subject, &other, &stored)
                .await
                .unwrap()
        );
        let mut moved_work = stored.clone();
        let card = moved_work
            .feed
            .shelves
            .iter_mut()
            .flat_map(|shelf| shelf.items.iter_mut())
            .next()
            .expect("a shown card");
        card.work_id = Some(held_work);
        assert!(
            !ranked_from_current_inputs(&library, &subject, &other, &moved_work)
                .await
                .unwrap()
        );

        // A candidate the ranking read moved, shown or not, or the wishlist
        // queue it read did: it ranks again.
        let mut read_other = stored.clone();
        if let Some(scored) = read_other.scored.as_mut() {
            scored.candidates = Some("0000000000000000".into());
        }
        assert!(
            !ranked_from_current_inputs(&library, &subject, &other, &read_other)
                .await
                .unwrap()
        );
        let mut queue_moved = stored.clone();
        if let Some(scored) = queue_moved.scored.as_mut() {
            scored.queue = Some("0000000000000000".into());
        }
        assert!(
            !ranked_from_current_inputs(&library, &subject, &other, &queue_moved)
                .await
                .unwrap()
        );
        let feeds_moved = {
            let mut moved = stored.clone();
            if let Some(scored) = moved.scored.as_mut() {
                scored.feeds = Some("0000000000000000".into());
            }
            moved
        };
        assert!(
            !ranked_from_current_inputs(&library, &subject, &other, &feeds_moved)
                .await
                .unwrap()
        );

        // A store's rows were deleted and no fetch finished since: no row
        // is newer than the fetch, but the candidates read moved.
        library
            .replace_discover_candidates(
                &subject,
                CandidateStore::standalone("up"),
                SeedScope::Own,
                &[],
            )
            .await
            .unwrap();
        assert!(
            !ranked_from_current_inputs(&library, &subject, &other, &stored)
                .await
                .unwrap()
        );

        // A fetch that wrote a store's rows and stopped before finishing
        // is new input too.
        let pooled = pooled_titles(&library, "shop", &["partial"]).await;
        let rows: Vec<CandidateRef> = pooled
            .iter()
            .map(|p| CandidateRef {
                listing_id: p.listing_id.clone(),
                origin: String::new(),
                seed_title: None,
                seed_categories: None,
                starter_genre: None,
            })
            .collect();
        library
            .replace_discover_candidates(
                &subject,
                CandidateStore::standalone("shop"),
                SeedScope::Own,
                &rows,
            )
            .await
            .unwrap();
        assert!(
            !ranked_from_current_inputs(&library, &subject, &other, &stored)
                .await
                .unwrap()
        );
        // Once a ranking read those rows, they are not new input again
        // although no fetch finished since.
        let partial = rank_subject_feed(&library, &registry, &subject, &other)
            .await
            .unwrap();
        assert!(partial.stored && !partial.skipped);
        let after_partial = rank_subject_feed(&library, &registry, &subject, &other)
            .await
            .unwrap();
        assert!(after_partial.skipped);

        // A new fetch is new input.
        fetch_subject_candidates(&library, &registry, &subject, &other)
            .await
            .unwrap();
        let fetched = rank_subject_feed(&library, &registry, &subject, &other)
            .await
            .unwrap();
        assert!(fetched.stored && !fetched.skipped);
    }

    /// A model that is away: it names its space and embeds nothing.
    struct AwayModel(bookclerk_library::VectorSpace);

    #[async_trait::async_trait]
    impl crate::embed::Embedder for AwayModel {
        fn space(&self) -> &bookclerk_library::VectorSpace {
            &self.0
        }

        fn dimensions(&self) -> usize {
            4
        }

        async fn embed(&mut self, _texts: &[String]) -> Result<Vec<Vec<f32>>> {
            Err(crate::error::DiscoverError::message("the model is away"))
        }
    }

    #[tokio::test]
    async fn a_ranking_without_every_vector_is_made_again_once_they_can_be_had() {
        let library = bookclerk_db_testkit_store::sqlite::open_store_memory()
            .await
            .unwrap();
        library
            .upsert_account("audible", "acct", "us", Some("Main"), true, "audible")
            .await
            .unwrap();
        for (at, title) in ["Dragon Hoard", "Dragon Flight"].iter().enumerate() {
            let mut book =
                bookclerk_library::NewBook::minimal(format!("B00000{at}"), "acct", "us", *title);
            book.categories = Some("Fantasy".into());
            library.upsert_book(&book).await.unwrap();
        }
        let space = bookclerk_library::VectorSpace {
            model: "@embedder/topics".into(),
            revision: "r1".into(),
            packs: String::new(),
        };
        let with = |embedder: Option<Box<dyn crate::embed::Embedder>>| RecommendOptions {
            vectors: crate::embed::VectorSource::new(space.clone(), embedder),
            ..RecommendOptions::default()
        };
        crate::embed::embed_dirty_works(&library, &mut ThreeTopics(space.clone()), None)
            .await
            .unwrap();
        let subject = DiscoverSubject::Operator;
        let mut registry = SourceRegistry::new();
        registry.register(std::sync::Arc::new(FakeStore {
            id: "up",
            instance: None,
            deals: Some(vec!["d1", "d2"]),
            calls: std::sync::Arc::default(),
            price_calls: std::sync::Arc::default(),
            related: false,
        }));
        let none = with(None);
        let away = with(Some(Box::new(AwayModel(space.clone()))));
        let back = with(Some(Box::new(ThreeTopics(space.clone()))));
        fetch_subject_candidates(&library, &registry, &subject, &none)
            .await
            .unwrap();
        let rank = |opts: &RecommendOptions| {
            let opts = opts.clone();
            let (library, registry, subject) = (&library, &registry, &subject);
            async move {
                rank_subject_feed(library, registry, subject, &opts)
                    .await
                    .unwrap()
                    .skipped
            }
        };
        let missing = || async {
            let row = library.get_discover_feed(&subject).await.unwrap().unwrap();
            subject_feed_of(&subject, row)
                .unwrap()
                .scored
                .unwrap()
                .missing_vectors
        };
        // The model fails: the feed is stored without those similarities
        // and names texts that lack a vector.
        assert!(!rank(&away).await);
        let lacking = missing().await;
        assert!(!lacking.is_empty() && lacking.len() <= crate::stored_feed::MISSING_VECTOR_SAMPLE);
        // A node without the model can do no better, so it reuses the feed
        // until a vector for one of them is stored.
        assert!(rank(&none).await);
        let vector = crate::embed::vector_to_bytes(&[0.8, 0.5, 0.1, 0.1]);
        library
            .put_vectors(
                bookclerk_library::VECTOR_KIND_TEXT,
                &space,
                4,
                &[bookclerk_library::NewVector {
                    target_id: &lacking[0],
                    vector: &vector,
                    text_hash: &lacking[0],
                }],
            )
            .await
            .unwrap();
        assert!(!rank(&none).await);
        assert!(!missing().await.contains(&lacking[0]));
        assert!(rank(&none).await);
        // The model is back: the rest is filled in, and a ranking that had
        // every vector is reused by both nodes.
        assert!(!rank(&back).await);
        assert!(missing().await.is_empty());
        assert!(rank(&back).await);
        assert!(rank(&none).await);
    }

    #[tokio::test]
    async fn a_ranking_reads_the_taste_the_fetch_stored() {
        let (library, alice) = two_member_library().await;
        let subject = DiscoverSubject::User(alice.user_id.unwrap());
        let mut registry = SourceRegistry::new();
        registry.register(std::sync::Arc::new(FakeStore {
            id: "up",
            instance: None,
            deals: Some(vec!["d1", "d2"]),
            calls: std::sync::Arc::default(),
            price_calls: std::sync::Arc::default(),
            related: false,
        }));
        let opts = RecommendOptions::default();
        // With no stored taste, a ranking loads it and stores it.
        assert!(library
            .get_discover_taste(&subject)
            .await
            .unwrap()
            .is_none());
        rank_subject_feed(&library, &registry, &subject, &opts)
            .await
            .unwrap();
        assert!(library
            .get_discover_taste(&subject)
            .await
            .unwrap()
            .is_some());

        fetch_subject_candidates(&library, &registry, &subject, &opts)
            .await
            .unwrap();
        let row = library.get_discover_taste(&subject).await.unwrap().unwrap();
        assert_eq!(row.seed_scope, SeedScope::Own);
        let taste = StoredTaste::decode(&row.taste_json).unwrap();
        assert_eq!(
            taste.languages,
            crate::recommend::ShelfLanguages::of_preference(Some("en")).unwrap()
        );
        assert!(taste.shelf.owned_sources.contains("libro"));

        // The ranking takes the scope from the stored taste, not the library.
        library
            .put_discover_taste(&subject, &row.taste_json, None, SeedScope::Household)
            .await
            .unwrap();
        let ranked = rank_subject_feed(&library, &registry, &subject, &opts)
            .await
            .unwrap();
        assert_eq!(ranked.scope, SeedScope::Household);

        // A stored taste that does not decode is loaded again and replaced.
        library
            .put_discover_taste(&subject, "not json", None, SeedScope::Household)
            .await
            .unwrap();
        let ranked = rank_subject_feed(&library, &registry, &subject, &opts)
            .await
            .unwrap();
        assert_eq!(ranked.scope, SeedScope::Own);
        let row = library.get_discover_taste(&subject).await.unwrap().unwrap();
        assert!(StoredTaste::decode(&row.taste_json).is_some());

        // A title bought since the fetch drops out of the next ranking,
        // found by its product id without reading the library.
        let cards = |feed: &DiscoverFeed| -> Vec<String> {
            feed.shelves
                .iter()
                .flat_map(|s| &s.items)
                .filter_map(|c| c.candidate_product_id.clone())
                .collect()
        };
        let before =
            stored_subject_feed(&library, &subject, &[], &FeedWindow::Rows(usize::MAX), None)
                .await
                .unwrap()
                .unwrap();
        assert!(cards(&before.feed).contains(&"d1".to_string()));
        let mut book =
            bookclerk_library::NewBook::minimal("d1", "alice@example.com", "us", "Deal d1");
        book.source = "libro".into();
        book.plugin_key = "libro".into();
        book.asin = None;
        library.upsert_book(&book).await.unwrap();
        rank_subject_feed(&library, &registry, &subject, &opts)
            .await
            .unwrap();
        let after =
            stored_subject_feed(&library, &subject, &[], &FeedWindow::Rows(usize::MAX), None)
                .await
                .unwrap()
                .unwrap();
        assert!(!cards(&after.feed).contains(&"d1".to_string()));
        assert!(cards(&after.feed).contains(&"d2".to_string()));
    }

    /// Unpriced titles of store `store`, recorded into the pool and read
    /// back as the fetch reads them.
    async fn pooled_titles(
        library: &LibraryStore,
        store: &str,
        products: &[&str],
    ) -> Vec<PooledCandidate> {
        let now = Utc::now();
        let listings: Vec<_> = products
            .iter()
            .map(|p| {
                let hit = CatalogHit {
                    product_id: (*p).to_string(),
                    title: format!("Title {p}"),
                    work_kind: bookclerk_source::records::WorkKind::Book,
                    expression_kind: bookclerk_source::records::ExpressionKind::Narration,
                    media_kind: bookclerk_source::records::MediaKind::Audio,
                    ..CatalogHit::default()
                };
                catalog_listing(store, "us", &hit, now)
            })
            .collect();
        let hits: Vec<StoreCallHit> = library
            .record_catalog_listings(&listings)
            .await
            .unwrap()
            .ids
            .into_iter()
            .map(|id| StoreCallHit {
                listing_id: id.unwrap(),
                origin: String::new(),
                rank_hint: None,
            })
            .collect();
        let mut cache = AnswerCache::default();
        cache.pool(library, &hits, Reread::All).await.unwrap();
        candidates_from(store, &hits, &cache.listings).unwrap()
    }

    #[tokio::test]
    async fn replay_skips_an_unanswered_price_reservation_and_spends_only_remaining_slots() {
        let library = bookclerk_db_testkit_store::sqlite::open_store_memory()
            .await
            .unwrap();
        let fetch_id = enqueue_subject_fetch(&library, &DiscoverSubject::Operator).await;
        let prices = std::sync::Arc::default();
        let store = FakeStore {
            id: "price-replay",
            instance: None,
            calls: std::sync::Arc::default(),
            deals: Some(Vec::new()),
            price_calls: std::sync::Arc::clone(&prices),
            related: false,
        };
        let allowance = CallAllowance {
            fetch_id: &fetch_id,
            store_id: store.id,
            calls: 2,
        };
        let mut titles = pooled_titles(&library, store.id, &["a", "b", "c"]).await;
        // Simulate a crash before the first batch was sent. Its price call
        // is ambiguous and stays charged even though it produced no offer.
        assert!(
            allowance
                .reserve(&library, &format!("price:{}", titles[0].listing_id))
                .await
        );
        assert_eq!(
            price_candidates(&library, &store, &mut titles, "us", Some(allowance)).await,
            1
        );
        assert_eq!(prices.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(
            titles
                .iter()
                .map(|p| p.candidate.price_cents.is_some())
                .collect::<Vec<_>>(),
            [false, true, false]
        );
        let mut again = pooled_titles(&library, store.id, &["a", "b", "c"]).await;
        assert_eq!(
            price_candidates(&library, &store, &mut again, "us", Some(allowance)).await,
            1
        );
        assert_eq!(prices.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    /// A seed whose related list the catalog fill read is answered from the
    /// pool, its related titles in the store's order, and costs no store
    /// call; a store that does not answer related lists is still asked.
    #[tokio::test]
    async fn a_seed_with_a_fresh_related_list_is_answered_from_the_pool() {
        let library = bookclerk_db_testkit_store::sqlite::open_store_memory()
            .await
            .unwrap();
        let now = Utc::now();
        let hit = |id: &str| CatalogHit {
            product_id: id.to_string(),
            title: format!("Title {id}"),
            work_kind: bookclerk_source::records::WorkKind::Book,
            expression_kind: bookclerk_source::records::ExpressionKind::Narration,
            media_kind: bookclerk_source::records::MediaKind::Audio,
            ..CatalogHit::default()
        };
        let ids: Vec<String> = library
            .record_catalog_listings(
                &["B1", "R1", "R2"]
                    .map(|id| crate::pool::catalog_listing("rel", "us", &hit(id), now)),
            )
            .await
            .unwrap()
            .ids
            .into_iter()
            .map(Option::unwrap)
            .collect();
        library
            .record_listing_relations(
                &ids[0],
                bookclerk_library::RelationKind::Related,
                &[ids[2].clone(), ids[1].clone()],
                now,
            )
            .await
            .unwrap();
        let seeds = [SeedTitle {
            seed: bookclerk_source::ExpandSeed {
                source: String::from("rel"),
                product_id: String::from("B1"),
                title: String::from("Held"),
                authors: Some(String::from("Ann Author")),
                narrators: None,
                series: None,
                series_asin: None,
                asin: None,
                isbn: None,
                region: String::from("us"),
            },
            categories: None,
            wished: None,
        }];
        let plan = FetchPlan {
            seeds: &seeds,
            taste_genres: &[],
            starter_genres: &[],
            region: "us",
            budget: 5,
            allowance: None,
            exclude_series_sets: false,
            followed: Some(&[]),
        };
        let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let store = FakeStore {
            id: "rel",
            instance: None,
            deals: Some(Vec::new()),
            calls: std::sync::Arc::clone(&calls),
            price_calls: std::sync::Arc::default(),
            related: true,
        };
        let fetched = fetch_one_store(&library, &store, &plan).await;
        // Only the deals call reached the store.
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
        let found: Vec<(&str, &str)> = fetched
            .candidates
            .iter()
            .map(|p| (p.candidate.product_id.as_str(), p.candidate.origin.as_str()))
            .collect();
        assert_eq!(
            found,
            [
                ("R2", "rel related to “Held”"),
                ("R1", "rel related to “Held”")
            ]
        );

        let plain_calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let plain = FakeStore {
            id: "rel",
            instance: None,
            deals: Some(Vec::new()),
            calls: std::sync::Arc::clone(&plain_calls),
            price_calls: std::sync::Arc::default(),
            related: false,
        };
        fetch_one_store(&library, &plain, &plan).await;
        assert_eq!(plain_calls.load(std::sync::atomic::Ordering::SeqCst), 2);
    }

    /// A wish whose work the pool lists at the store is answered from that
    /// listing's related list too. The recording and marketplace must be
    /// the wish's, and a wish no work is known of is still searched for.
    #[tokio::test]
    async fn a_wish_with_a_fresh_related_list_is_answered_from_the_pool() {
        let library = bookclerk_db_testkit_store::sqlite::open_store_memory()
            .await
            .unwrap();
        let now = Utc::now();
        let hit = |id: &str| CatalogHit {
            product_id: id.to_string(),
            title: format!("Title {id}"),
            work_kind: bookclerk_source::records::WorkKind::Book,
            expression_kind: bookclerk_source::records::ExpressionKind::Narration,
            media_kind: bookclerk_source::records::MediaKind::Audio,
            ..CatalogHit::default()
        };
        // The wished work, sold here and at another store whose related
        // list must not answer for this one.
        let ids: Vec<String> = library
            .record_catalog_listings(&[
                crate::pool::catalog_listing("rel", "us", &hit("W1"), now),
                crate::pool::catalog_listing("rel", "us", &hit("R1"), now),
                crate::pool::catalog_listing("rel", "us", &hit("R2"), now),
                crate::pool::catalog_listing("rel", "de", &hit("D1"), now),
            ])
            .await
            .unwrap()
            .ids
            .into_iter()
            .map(Option::unwrap)
            .collect();
        for from in [&ids[0], &ids[3]] {
            library
                .record_listing_relations(
                    from,
                    bookclerk_library::RelationKind::Related,
                    &[ids[2].clone(), ids[1].clone()],
                    now,
                )
                .await
                .unwrap();
        }
        let listings = library.catalog_listings(&ids).await.unwrap();
        let listing = |product: &str| {
            listings
                .iter()
                .find(|l| l.product_id == product)
                .unwrap()
                .clone()
        };
        let track = |kind| bookclerk_library::RecordingTrack {
            kind,
            abridged: false,
            language: None,
        };
        // Each wish has a title of its own, so no case reads the cached
        // search of another.
        let wish = |title: &str, product: &str, kind| {
            let listing = listing(product);
            SeedTitle::from_wish(title, None, None, Some("9780441172719".into())).wishing_for(
                listing.work_id.as_deref().unwrap(),
                kind,
                Some(listing.edition_id),
            )
        };
        let narrated = Some(track(bookclerk_library::RecordingKind::Narration));
        let dramatised = Some(track(bookclerk_library::RecordingKind::Dramatisation));
        for (title, seed, calls_made) in [
            ("Wished", wish("Wished", "W1", narrated.clone()), 1),
            ("Any audio", wish("Any audio", "W1", None), 1),
            ("Another track", wish("Another track", "W1", dramatised), 2),
            ("Another market", wish("Another market", "D1", narrated), 2),
            (
                "No known work",
                SeedTitle::from_wish("No known work", None, None, None).wishing_for("", None, None),
                2,
            ),
        ] {
            let seeds = [seed];
            let plan = FetchPlan {
                seeds: &seeds,
                taste_genres: &[],
                starter_genres: &[],
                region: "us",
                budget: 5,
                allowance: None,
                exclude_series_sets: false,
                followed: Some(&[]),
            };
            let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let store = FakeStore {
                id: "rel",
                instance: None,
                deals: Some(Vec::new()),
                calls: std::sync::Arc::clone(&calls),
                price_calls: std::sync::Arc::default(),
                related: true,
            };
            let fetched = fetch_one_store(&library, &store, &plan).await;
            // The deals call always reaches the store.
            assert_eq!(
                calls.load(std::sync::atomic::Ordering::SeqCst),
                calls_made,
                "{title}"
            );
            let found: Vec<(&str, &str)> = fetched
                .candidates
                .iter()
                .map(|p| (p.candidate.product_id.as_str(), p.candidate.origin.as_str()))
                .filter(|(_, origin)| origin.starts_with("rel related to"))
                .collect();
            let origin = format!("rel related to “{title}”");
            let pooled = [("R2", origin.as_str()), ("R1", origin.as_str())];
            let expected: &[(&str, &str)] = if calls_made == 1 { &pooled } else { &[] };
            assert_eq!(found, expected, "{title}");
        }
    }

    /// A followed series' books the library lacks come into the store's
    /// fetch from the pool, filed under the follow, at no store call.
    #[tokio::test]
    async fn a_followed_series_brings_its_books_into_the_fetch() {
        use bookclerk_resolve as resolve;
        let library = bookclerk_db_testkit_store::sqlite::open_store_memory()
            .await
            .unwrap();
        let draft = resolve::ListingDraft {
            plugin_key: "rel".into(),
            marketplace: Some("us".into()),
            product_id: "S2".into(),
            work_kind: Some(resolve::WorkKind::Book),
            expression_kind: Some(resolve::ExpressionKind::Narration),
            media_kind: Some(resolve::MediaKind::Audio),
            language: Some("en".into()),
            title: "Book Two".into(),
            series: vec![("Saga".into(), Some("2".into()))],
            store_ids: vec![resolve::DraftStoreId {
                kind: Some(resolve::StoreEntityKind::Series),
                name: "Saga".into(),
                value: "SAGA".into(),
            }],
            ..resolve::ListingDraft::default()
        };
        library
            .record_catalog_listing(&resolve::Listing::from_draft(&draft).unwrap())
            .await
            .unwrap();
        let series = library
            .library_entities_page(bookclerk_library::BrowseKind::Series, None, 10, None, None)
            .await
            .unwrap();
        assert!(series.rows.is_empty(), "nothing is held");
        let by_work = library.series_of_works(&[], None).await.unwrap();
        assert!(by_work.is_empty());
        // The series' id, through the work's names.
        let listing = library
            .catalog_listings(
                &library
                    .pooled_products(&[bookclerk_library::ListedProduct::new("rel", "us", "S2")])
                    .await
                    .unwrap()
                    .into_values()
                    .map(|l| l.id)
                    .collect::<Vec<_>>(),
            )
            .await
            .unwrap()
            .remove(0);
        let work = listing.work_id.clone().unwrap();
        let series_id = library
            .series_of_works(&[work], None)
            .await
            .unwrap()
            .remove(0)
            .entity
            .id;
        let subject = DiscoverSubject::Operator;
        library
            .set_follow(
                &subject,
                None,
                &bookclerk_library::FollowChoice {
                    kind: bookclerk_library::FollowKind::Series,
                    id: &series_id,
                    notify: Some(true),
                    wish_track: None,
                },
                bookclerk_library::ChangeOrigin::Patron,
            )
            .await
            .unwrap()
            .unwrap();
        let followed = followed_listings(&library, &subject).await.unwrap();
        assert_eq!(followed.len(), 1);
        let plan = FetchPlan {
            seeds: &[],
            taste_genres: &[],
            starter_genres: &[],
            region: "us",
            budget: 5,
            allowance: None,
            exclude_series_sets: false,
            followed: Some(&followed),
        };
        let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let store = FakeStore {
            id: "rel",
            instance: None,
            deals: Some(Vec::new()),
            calls: std::sync::Arc::clone(&calls),
            price_calls: std::sync::Arc::default(),
            related: false,
        };
        let fetched = fetch_one_store(&library, &store, &plan).await;
        assert!(fetched.answered);
        // The store itself returned nothing, so its earlier rows stay.
        assert!(!fetched.complete);
        let found: Vec<(&str, &str)> = fetched
            .candidates
            .iter()
            .map(|p| (p.candidate.product_id.as_str(), p.candidate.origin.as_str()))
            .collect();
        assert_eq!(found, [("S2", "you follow Saga")]);
        // Only the deals call reached the store.
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
        // Another store's fetch brings none of them.
        let other = FakeStore {
            id: "other",
            instance: None,
            deals: Some(Vec::new()),
            calls: std::sync::Arc::default(),
            price_calls: std::sync::Arc::default(),
            related: false,
        };
        assert!(fetch_one_store(&library, &other, &plan)
            .await
            .candidates
            .is_empty());

        // A store this fetch does not ask still has its follow parts
        // rewritten from the follows read afresh, keeping other origins.
        let key = CandidateStore {
            key: "rel",
            source: "rel",
        };
        let stored = |origin: &str| CandidateRef {
            listing_id: listing.id.clone(),
            origin: origin.to_string(),
            seed_title: None,
            seed_categories: None,
            starter_genre: None,
        };
        let origins = || async {
            library
                .list_discover_candidates(&subject)
                .await
                .unwrap()
                .into_iter()
                .filter(|c| c.store_key == "rel")
                .map(|c| c.origin)
                .collect::<Vec<_>>()
        };
        // A stored row from a deal gains the part of a follow naming it.
        library
            .replace_discover_candidates(
                &subject,
                key,
                SeedScope::Household,
                &[stored("rel deals")],
            )
            .await
            .unwrap();
        refresh_follow_origins(
            &library,
            &subject,
            key,
            SeedScope::Household,
            &store_followed(&followed, "rel", "us"),
        )
        .await
        .unwrap();
        assert_eq!(origins().await, ["rel deals; you follow Saga"]);
        library
            .replace_discover_candidates(&subject, key, SeedScope::Household, &[])
            .await
            .unwrap();
        // A followed listing not stored yet comes in from the pool.
        let listed = store_followed(&followed, "rel", "us");
        assert_eq!(listed.len(), 1);
        refresh_follow_origins(&library, &subject, key, SeedScope::Household, &listed)
            .await
            .unwrap();
        assert_eq!(origins().await, ["you follow Saga"]);
        library
            .replace_discover_candidates(
                &subject,
                key,
                SeedScope::Household,
                &[stored("you follow Gone; rel deals")],
            )
            .await
            .unwrap();
        refresh_follow_origins(&library, &subject, key, SeedScope::Household, &listed)
            .await
            .unwrap();
        assert_eq!(origins().await, ["rel deals; you follow Saga"]);
        refresh_follow_origins(&library, &subject, key, SeedScope::Household, &[])
            .await
            .unwrap();
        assert_eq!(
            origins().await,
            ["rel deals"],
            "an unfollow strips its part"
        );
        library
            .replace_discover_candidates(
                &subject,
                key,
                SeedScope::Household,
                &[stored("you follow Gone")],
            )
            .await
            .unwrap();
        refresh_follow_origins(&library, &subject, key, SeedScope::Household, &[])
            .await
            .unwrap();
        assert!(
            origins().await.is_empty(),
            "a row only a follow brought goes"
        );
    }

    /// A genre browse that found a title before one of the person's books
    /// did does not hide that the book led to it; a seed already there
    /// stays.
    #[test]
    fn a_row_takes_the_seed_of_a_later_find() {
        let mut row = CandidateRef {
            listing_id: "listing".into(),
            origin: "audible genre search (Fantasy)".into(),
            seed_title: None,
            seed_categories: None,
            starter_genre: Some("Fantasy".into()),
        };
        join_seed(&mut row, None, Some("Ignored".into()));
        assert_eq!((&row.seed_title, &row.seed_categories), (&None, &None));
        join_seed(&mut row, Some("Dune".into()), Some("Space Opera".into()));
        join_seed(&mut row, Some("Emma".into()), Some("Classics".into()));
        assert_eq!(row.seed_title.as_deref(), Some("Dune"));
        assert_eq!(row.seed_categories.as_deref(), Some("Space Opera"));
        assert_eq!(row.starter_genre.as_deref(), Some("Fantasy"));
    }

    /// A work both its author's and its narrator's follow name keeps both, so
    /// the narrator's never hides the author's.
    #[tokio::test]
    async fn a_followed_listing_names_every_follow_of_its_work() {
        use bookclerk_library::{FollowChoice, FollowKind, PersonRole};
        use bookclerk_resolve as resolve;
        let library = bookclerk_db_testkit_store::sqlite::open_store_memory()
            .await
            .unwrap();
        let draft = resolve::ListingDraft {
            plugin_key: "rel".into(),
            marketplace: Some("us".into()),
            product_id: "P1".into(),
            work_kind: Some(resolve::WorkKind::Book),
            expression_kind: Some(resolve::ExpressionKind::Narration),
            media_kind: Some(resolve::MediaKind::Audio),
            title: "Book One".into(),
            credits: vec![
                ("Ann Author".into(), resolve::CreditRole::Author, None),
                ("Ned Reader".into(), resolve::CreditRole::Narrator, None),
            ],
            ..resolve::ListingDraft::default()
        };
        library
            .record_catalog_listing(&resolve::Listing::from_draft(&draft).unwrap())
            .await
            .unwrap();
        let product = bookclerk_library::ListedProduct::new("rel", "us", "P1");
        let pooled = library.pooled_products(&[product]).await.unwrap();
        let listing = pooled.into_values().next().unwrap();
        let listing = library
            .catalog_listings(&[listing.id])
            .await
            .unwrap()
            .remove(0);
        let works = [listing.work_id.unwrap()];
        let subject = DiscoverSubject::Operator;
        for (role, expected) in [
            (PersonRole::Narrator, "you follow (narrator) Ned Reader"),
            (
                PersonRole::Author,
                "you follow Ann Author; you follow (narrator) Ned Reader",
            ),
        ] {
            let person = library.people_of_works(&works, role).await.unwrap();
            let choice = FollowChoice {
                kind: FollowKind::Person,
                id: &person[0].entity.id,
                notify: Some(true),
                wish_track: None,
            };
            library
                .set_follow(
                    &subject,
                    None,
                    &choice,
                    bookclerk_library::ChangeOrigin::Patron,
                )
                .await
                .unwrap();
            let followed = followed_listings(&library, &subject).await.unwrap();
            let origins: Vec<&str> = followed.iter().map(|f| f.origin.as_str()).collect();
            assert_eq!(origins, [expected]);
            assert_eq!(
                follows_writer_or_series(&followed[0].origin),
                role == PersonRole::Author
            );
        }
    }

    /// A follow of somebody the patron's scope hides in one role brings
    /// nothing in the other, where a card would name them.
    #[tokio::test]
    async fn a_followed_person_the_scope_hides_brings_no_listing() {
        use bookclerk_control_plane::{
            set_patron_scope, ExplicitContent, PatronScope, RuleEffect, ScopeField, ScopeRule,
        };
        use bookclerk_library::{FollowChoice, FollowKind, PersonRole};
        use bookclerk_resolve as resolve;
        let library = bookclerk_db_testkit_store::sqlite::open_store_memory()
            .await
            .unwrap();
        let draft = resolve::ListingDraft {
            plugin_key: "rel".into(),
            marketplace: Some("us".into()),
            product_id: "P1".into(),
            work_kind: Some(resolve::WorkKind::Book),
            expression_kind: Some(resolve::ExpressionKind::Narration),
            media_kind: Some(resolve::MediaKind::Audio),
            title: "Book One".into(),
            credits: vec![
                ("Ann Author".into(), resolve::CreditRole::Author, None),
                ("Ned Reader".into(), resolve::CreditRole::Narrator, None),
            ],
            ..resolve::ListingDraft::default()
        };
        library
            .record_catalog_listing(&resolve::Listing::from_draft(&draft).unwrap())
            .await
            .unwrap();
        let product = bookclerk_library::ListedProduct::new("rel", "us", "P1");
        let pooled = library.pooled_products(&[product]).await.unwrap();
        let listing = pooled.into_values().next().unwrap();
        let listing = library
            .catalog_listings(&[listing.id])
            .await
            .unwrap()
            .remove(0);
        let patron = library
            .create_user(bookclerk_library::UserRole::Member, Some("Riley"), None)
            .await
            .unwrap();
        let subject = DiscoverSubject::User(patron.id);
        let person = library
            .people_of_works(&[listing.work_id.unwrap()], PersonRole::Narrator)
            .await
            .unwrap();
        let choice = FollowChoice {
            kind: FollowKind::Person,
            id: &person[0].entity.id,
            notify: Some(true),
            wish_track: None,
        };
        library
            .set_follow(
                &subject,
                None,
                &choice,
                bookclerk_library::ChangeOrigin::Patron,
            )
            .await
            .unwrap();
        assert_eq!(
            followed_listings(&library, &subject).await.unwrap().len(),
            1
        );
        // A card stored before the rule names them in its reason, until the
        // ranking that follows the rule.
        let row = CandidateRef {
            listing_id: listing.id.clone(),
            origin: "rel deals; you follow (narrator) Ned Reader".into(),
            seed_title: None,
            seed_categories: None,
            starter_genre: None,
        };
        let key = CandidateStore {
            key: "rel",
            source: "rel",
        };
        library
            .replace_discover_candidates(&subject, key, SeedScope::Household, &[row])
            .await
            .unwrap();
        let ranked = || async {
            let opts = RecommendOptions::default();
            let report = rank_subject_feed(&library, &SourceRegistry::new(), &subject, &opts)
                .await
                .unwrap();
            assert!(report.stored && report.cards > 0, "{report:?}");
            let stored = library.get_discover_feed(&subject).await.unwrap();
            stored.unwrap().feed_json.contains("Ned Reader")
        };
        assert!(ranked().await);
        let scope = PatronScope {
            rules: vec![ScopeRule {
                field: ScopeField::Author,
                value: "Ned Reader".into(),
                effect: RuleEffect::Exclude,
            }],
            explicit: ExplicitContent::default(),
        };
        set_patron_scope(&library, patron.id, Some(scope))
            .await
            .unwrap();
        assert!(followed_listings(&library, &subject)
            .await
            .unwrap()
            .is_empty());
        assert!(!ranked().await);
    }

    /// A stored reason loses the follows whose name the patron may no
    /// longer see, and keeps the rest.
    #[test]
    fn a_stored_origin_drops_the_names_the_scope_hides() {
        use bookclerk_library::{WorkFacet, WorkScope};
        let hides = |facet, key: &str| WorkScope {
            exclude: vec![(facet, key.to_string())],
            ..WorkScope::default()
        };
        let person = hides(WorkFacet::Author, "ned reader");
        let origin = "rel deals; you follow (narrator) Ned Reader; you follow Ann Author";
        assert_eq!(
            without_hidden_follows(origin, &person).as_deref(),
            Some("rel deals; you follow Ann Author")
        );
        assert_eq!(
            without_hidden_follows("you follow Ned Reader", &person),
            None
        );
        // A seed that shares the name is no follow, and no origin stays none.
        for kept in ["related to “Ned Reader”", "Ned Reader", ""] {
            assert_eq!(without_hidden_follows(kept, &person).as_deref(), Some(kept));
        }
        let series = hides(WorkFacet::Series, "saga");
        assert_eq!(without_hidden_follows("you follow Saga", &series), None);
        assert_eq!(
            without_hidden_follows("you follow (narrator) Saga", &series).as_deref(),
            Some("you follow (narrator) Saga")
        );
    }

    /// Only a followed series or author speaks for a children's book, whoever
    /// reads the listing the follow brought.
    #[test]
    fn a_followed_narrator_does_not_speak_for_a_childrens_book() {
        let narrator = follow_origin(true, "Kenneth Branagh");
        let author = follow_origin(false, "C. S. Lewis");
        assert!(from_a_follow(&narrator) && !follows_writer_or_series(&narrator));
        assert!(!follows_writer_or_series(&format!("deals; {narrator}")));
        assert!(follows_writer_or_series(&format!("{narrator}; {author}")));
        assert!(follows_writer_or_series(&format!("deals; {author}")));
        assert!(follows_writer_or_series(&follow_origin(
            false,
            "The Chronicles of Narnia"
        )));
        assert!(!follows_writer_or_series("related to “You”"));
        assert_eq!(without_follow_origin(&narrator), None);
    }

    /// A listing a deal and a follow both found keeps the follow in its
    /// origin; a kept row loses its follow parts, which the fetch rewrites.
    #[test]
    fn follow_origins_join_and_strip() {
        let mut origin = String::from("chirp top deals");
        join_follow_origin(&mut origin, "you follow Saga");
        join_follow_origin(&mut origin, "you follow Saga");
        join_follow_origin(&mut origin, "libro related to “Dune”");
        assert_eq!(origin, "chirp top deals; you follow Saga");
        assert!(from_a_follow(&origin));
        assert_eq!(
            without_follow_origin(&origin).as_deref(),
            Some("chirp top deals")
        );
        assert_eq!(without_follow_origin("you follow Saga"), None);
        // A row with no origin at all is kept as it is.
        assert_eq!(without_follow_origin("").as_deref(), Some(""));
        let mut fresh = String::from("you follow Saga");
        join_other_origin(&mut fresh, "chirp top deals; you follow Old");
        assert_eq!(fresh, "you follow Saga; chirp top deals");
        let mut empty = String::new();
        join_follow_origin(&mut empty, "you follow Saga");
        assert_eq!(empty, "you follow Saga");
    }

    /// Prices answered once are stored on the listings for every later
    /// fetch, so a refresh only asks the store about titles it has not priced.
    #[tokio::test]
    async fn a_price_is_asked_for_once_a_day() {
        let library = bookclerk_db_testkit_store::sqlite::open_store_memory()
            .await
            .unwrap();
        let price_calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let store = FakeStore {
            id: "memo",
            instance: None,
            deals: Some(Vec::new()),
            calls: std::sync::Arc::default(),
            price_calls: std::sync::Arc::clone(&price_calls),
            related: false,
        };
        // Two seeds found "a": one question, both copies priced.
        let mut first = pooled_titles(&library, "memo", &["a", "b", "a"]).await;
        assert_eq!(
            price_candidates(&library, &store, &mut first, "us", None).await,
            3
        );
        assert_eq!(price_calls.load(std::sync::atomic::Ordering::SeqCst), 2);
        let mut again = pooled_titles(&library, "memo", &["a", "b", "c"]).await;
        assert_eq!(
            price_candidates(&library, &store, &mut again, "us", None).await,
            3
        );
        // Only "c" reached the store; "a" and "b" came from their offers.
        assert_eq!(price_calls.load(std::sync::atomic::Ordering::SeqCst), 3);
        assert!(again
            .iter()
            .all(|p| p.candidate.price_label.as_deref() == Some("$12.34")));
    }

    /// A 429 during a fetch pauses the store, and a paused store is not asked.
    #[tokio::test]
    async fn a_rate_limited_store_is_left_alone_by_the_fetch() {
        let library = bookclerk_db_testkit_store::sqlite::open_store_memory()
            .await
            .unwrap();
        let price_calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let store = FakeStore {
            id: "limited",
            instance: None,
            deals: Some(Vec::new()),
            calls: std::sync::Arc::default(),
            price_calls: std::sync::Arc::clone(&price_calls),
            related: false,
        };
        for _ in 0..2 {
            let mut batch = pooled_titles(&library, "limited", &["a", "b"]).await;
            assert_eq!(
                price_candidates(&library, &store, &mut batch, "us", None).await,
                0
            );
            assert!(batch.iter().all(|p| p.candidate.price_cents.is_none()));
        }
        assert_eq!(price_calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn each_store_saves_alone_and_a_failed_store_keeps_its_rows() {
        let library = bookclerk_db_testkit_store::sqlite::open_store_memory()
            .await
            .unwrap();
        let subject = DiscoverSubject::User(1);
        let old = pooled_titles(&library, "down", &["old"]).await;
        library
            .replace_discover_candidates(
                &subject,
                CandidateStore::standalone("down"),
                SeedScope::Household,
                &[CandidateRef {
                    listing_id: old[0].listing_id.clone(),
                    origin: String::new(),
                    seed_title: None,
                    seed_categories: None,
                    starter_genre: None,
                }],
            )
            .await
            .unwrap();
        let up_calls = std::sync::Arc::default();
        let down_calls = std::sync::Arc::default();
        let mut registry = SourceRegistry::new();
        registry.register(std::sync::Arc::new(FakeStore {
            id: "up",
            instance: None,
            deals: Some(vec!["a", "b"]),
            calls: std::sync::Arc::clone(&up_calls),
            price_calls: std::sync::Arc::default(),
            related: false,
        }));
        registry.register(std::sync::Arc::new(FakeStore {
            id: "down",
            instance: None,
            deals: None,
            calls: std::sync::Arc::clone(&down_calls),
            price_calls: std::sync::Arc::default(),
            related: false,
        }));
        let opts = RecommendOptions::default();

        let report = fetch_subject_candidates(&library, &registry, &subject, &opts)
            .await
            .unwrap();
        assert_eq!(report.stores_saved, 1);
        assert_eq!(report.stores_failed, vec![String::from("down")]);
        assert_eq!(report.candidates, 2);
        let rows = library.list_discover_candidates(&subject).await.unwrap();
        let mut by_store: Vec<(&str, &str)> = rows
            .iter()
            .map(|r| (r.source.as_str(), r.listing.product_id.as_str()))
            .collect();
        by_store.sort_unstable();
        assert_eq!(by_store.len(), 3, "{by_store:?}");
        assert!(by_store.contains(&("down", "old")));

        // A second person with the same seeds reuses the cached answers.
        let before = up_calls.load(std::sync::atomic::Ordering::SeqCst);
        fetch_subject_candidates(&library, &registry, &DiscoverSubject::User(2), &opts)
            .await
            .unwrap();
        assert_eq!(up_calls.load(std::sync::atomic::Ordering::SeqCst), before);
        // Failures are not cached: the down store is asked again.
        assert!(down_calls.load(std::sync::atomic::Ordering::SeqCst) >= 2);
    }

    #[tokio::test]
    async fn an_empty_answer_keeps_the_store_rows_and_is_not_cached() {
        let library = bookclerk_db_testkit_store::sqlite::open_store_memory()
            .await
            .unwrap();
        let subject = DiscoverSubject::User(1);
        let old = pooled_titles(&library, "quiet", &["old"]).await;
        library
            .replace_discover_candidates(
                &subject,
                CandidateStore::standalone("quiet"),
                SeedScope::Household,
                &[CandidateRef {
                    listing_id: old[0].listing_id.clone(),
                    origin: String::new(),
                    seed_title: None,
                    seed_categories: None,
                    starter_genre: None,
                }],
            )
            .await
            .unwrap();
        let calls = std::sync::Arc::default();
        let mut registry = SourceRegistry::new();
        registry.register(std::sync::Arc::new(FakeStore {
            id: "quiet",
            instance: None,
            deals: Some(Vec::new()),
            calls: std::sync::Arc::clone(&calls),
            price_calls: std::sync::Arc::default(),
            related: false,
        }));
        let opts = RecommendOptions::default();
        for _ in 0..2 {
            let report = fetch_subject_candidates(&library, &registry, &subject, &opts)
                .await
                .unwrap();
            assert_eq!(report.stores_failed, vec![String::from("quiet")]);
        }
        let rows = library.list_discover_candidates(&subject).await.unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].listing.product_id, "old");
        // The empty deals answer was not cached, so both fetches asked.
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 2);
    }

    /// The genres a taste leans to are filled from the pool at no store
    /// call: listings the store named itself, compilations, titles in
    /// another language and held ones are left out, and what the pool
    /// brought before gives way to what it brings now.
    #[tokio::test]
    async fn the_pool_fills_the_genres_a_taste_leans_to() {
        let library = bookclerk_db_testkit_store::sqlite::open_store_memory()
            .await
            .unwrap();
        let now = Utc::now();
        let hit = |product: &str, title: &str, language: &str| {
            let hit = CatalogHit {
                product_id: product.to_string(),
                title: title.to_string(),
                categories: Some("Science Fiction".into()),
                language: Some(language.to_string()),
                work_kind: bookclerk_source::records::WorkKind::Book,
                expression_kind: bookclerk_source::records::ExpressionKind::Narration,
                media_kind: bookclerk_source::records::MediaKind::Audio,
                ..CatalogHit::default()
            };
            catalog_listing("up", "us", &hit, now)
        };
        let ids = library
            .record_catalog_listings(&[
                hit("named", "Named By The Store", "en"),
                hit("pooled", "Known From Before", "en"),
                hit("german", "Der Wüstenplanet", "de"),
                hit("set", "Saga Books 1-3", "en"),
                hit("held", "Held Already", "en"),
            ])
            .await
            .unwrap()
            .ids;
        let id = |at: usize| ids[at].clone().unwrap();
        let genres = [String::from("Science Fiction")];
        let owned = OwnedIdentities {
            products: HashSet::from([String::from("up:held")]),
            ..OwnedIdentities::default()
        };
        let filled = pooled_genre_rows(
            &library,
            &GenreFill {
                store: "up",
                plugin_key: "up",
                region: "us",
                genres: &genres,
                languages: &crate::recommend::ShelfLanguages::of_preference(Some("en")).unwrap(),
                exclude_series_sets: true,
            },
            &owned,
        )
        .await
        .unwrap();
        let mut rows = vec![CandidateRef {
            listing_id: id(0),
            origin: "up popular in Science Fiction".into(),
            seed_title: None,
            seed_categories: None,
            starter_genre: Some("Science Fiction".into()),
        }];
        add_genre_rows(&mut rows, filled);
        let named: Vec<(&str, bool)> = rows
            .iter()
            .map(|row| (row.listing_id.as_str(), only_pool_listed(&row.origin)))
            .collect();
        let (first, second) = (id(0), id(1));
        assert_eq!(named, [(first.as_str(), false), (second.as_str(), true)]);
        assert_eq!(rows[1].starter_genre.as_deref(), Some("Science Fiction"));

        // Each part of what is stored waits for its own source.
        let (store, pool) = ("up deals", rows[1].origin.as_str());
        let both = format!("{store}; {pool}");
        for (origin, answered, pool_read, kept) in [
            (pool, true, false, Some(pool)),
            (pool, false, true, None),
            (store, true, false, None),
            (store, false, true, Some(store)),
            (&both, true, false, Some(pool)),
            (&both, false, true, Some(store)),
            (&both, false, false, Some(both.as_str())),
            (&both, true, true, None),
        ] {
            assert_eq!(
                kept_origin(origin, answered, pool_read).as_deref(),
                kept,
                "{origin} {answered} {pool_read}"
            );
        }

        // One genre adds no more than its share.
        let many: Vec<CandidateRef> = (0..POOL_GENRE_TITLES + 5)
            .map(|n| CandidateRef {
                listing_id: format!("l{n}"),
                ..rows[1].clone()
            })
            .collect();
        let mut rows = Vec::new();
        add_genre_rows(&mut rows, vec![many]);
        assert_eq!(rows.len(), POOL_GENRE_TITLES);
    }

    /// A store that does not answer keeps its rows, but not titles browsed
    /// for a genre the fetch no longer browses: a starter genre from when
    /// the taste was thin would otherwise keep its shelf for good.
    #[tokio::test]
    async fn a_silent_store_drops_titles_of_genres_no_longer_browsed() {
        let library = bookclerk_db_testkit_store::sqlite::open_store_memory()
            .await
            .unwrap();
        let subject = DiscoverSubject::User(1);
        let old = pooled_titles(&library, "quiet", &["seeded", "western"]).await;
        let row = |at: usize, genre: Option<&str>| CandidateRef {
            listing_id: old[at].listing_id.clone(),
            origin: String::new(),
            seed_title: None,
            seed_categories: None,
            starter_genre: genre.map(str::to_string),
        };
        library
            .replace_discover_candidates(
                &subject,
                CandidateStore::standalone("quiet"),
                SeedScope::Household,
                &[row(0, None), row(1, Some("Westerns"))],
            )
            .await
            .unwrap();
        let mut registry = SourceRegistry::new();
        registry.register(std::sync::Arc::new(FakeStore {
            id: "quiet",
            instance: None,
            deals: Some(Vec::new()),
            calls: std::sync::Arc::default(),
            price_calls: std::sync::Arc::default(),
            related: false,
        }));
        let report =
            fetch_subject_candidates(&library, &registry, &subject, &RecommendOptions::default())
                .await
                .unwrap();
        assert_eq!(report.stores_failed, vec![String::from("quiet")]);
        let rows = library.list_discover_candidates(&subject).await.unwrap();
        let kept: Vec<&str> = rows.iter().map(|r| r.listing.product_id.as_str()).collect();
        assert_eq!(kept, ["seeded"]);
        assert_eq!(rows[0].seed_scope, SeedScope::Household, "kept as stored");
        assert!(still_browsed(Some("fantasy"), &[String::from("Fantasy")]));
        assert!(!still_browsed(Some("Romance"), &[String::from("Fantasy")]));
        assert!(still_browsed(None, &[]));
    }

    /// Two instances of one storefront plugin (other accounts or
    /// marketplaces) keep their own candidate rows and their own cached
    /// answers: neither fetch replaces the other's rows, and the second
    /// instance asks the store instead of reading the first's answer.
    #[tokio::test]
    async fn two_instances_of_one_store_keep_their_own_rows_and_answers() {
        let library = bookclerk_db_testkit_store::sqlite::open_store_memory()
            .await
            .unwrap();
        let subject = DiscoverSubject::User(1);
        let fetch = |instance: &'static str, deal: &'static str| {
            let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let mut registry = SourceRegistry::new();
            registry.register(std::sync::Arc::new(FakeStore {
                id: "shop",
                instance: Some(instance),
                deals: Some(vec![deal]),
                calls: std::sync::Arc::clone(&calls),
                price_calls: std::sync::Arc::default(),
                related: false,
            }));
            (registry, calls)
        };
        let opts = RecommendOptions {
            storefront_max_remote_calls: 1,
            ..RecommendOptions::default()
        };
        let (us, us_calls) = fetch("i-shop-us", "us-deal");
        let (uk, uk_calls) = fetch("i-shop-uk", "uk-deal");
        fetch_subject_candidates(&library, &us, &subject, &opts)
            .await
            .unwrap();
        fetch_subject_candidates(&library, &uk, &subject, &opts)
            .await
            .unwrap();
        assert_eq!(us_calls.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(
            uk_calls.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "the second instance asked instead of reading the first's answer"
        );
        let mut rows: Vec<(String, String, String)> = library
            .list_discover_candidates(&subject)
            .await
            .unwrap()
            .into_iter()
            .map(|c| (c.store_key, c.source, c.listing.product_id))
            .collect();
        rows.sort();
        let row =
            |key: &str, product: &str| (key.to_string(), String::from("shop"), product.to_string());
        assert_eq!(
            rows,
            [row("i-shop-uk", "uk-deal"), row("i-shop-us", "us-deal")]
        );
        // A second fetch of the first instance reads its own cached answer.
        fetch_subject_candidates(&library, &us, &subject, &opts)
            .await
            .unwrap();
        assert_eq!(us_calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    /// A cached answer costs no store call, so it does not use up the
    /// store's budget: with room for one seed call, a second fetch reads
    /// the first seed's answer from the cache and asks about the next seed,
    /// and both seeds' titles stay among the candidates.
    #[tokio::test]
    async fn cached_answers_leave_the_budget_for_new_seeds() {
        let subject = DiscoverSubject::Operator;
        let calls = std::sync::Arc::default();
        let mut registry = SourceRegistry::new();
        registry.register(std::sync::Arc::new(FakeStore {
            id: "one",
            instance: None,
            deals: Some(vec!["d1"]),
            calls: std::sync::Arc::clone(&calls),
            price_calls: std::sync::Arc::default(),
            related: false,
        }));
        let (library, _) = two_member_library().await;
        // Deals plus one seed.
        let opts = RecommendOptions {
            storefront_max_remote_calls: 2,
            ..RecommendOptions::default()
        };
        let near = |library: &LibraryStore| {
            let library = library.clone();
            async move {
                let mut ids: Vec<String> = library
                    .list_discover_candidates(&DiscoverSubject::Operator)
                    .await
                    .unwrap()
                    .into_iter()
                    .map(|c| c.listing.product_id)
                    .filter(|id| id.starts_with("near-"))
                    .collect();
                ids.sort();
                ids
            }
        };
        fetch_subject_candidates(&library, &registry, &subject, &opts)
            .await
            .unwrap();
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 2);
        assert_eq!(near(&library).await.len(), 1, "one seed fits the budget");
        fetch_subject_candidates(&library, &registry, &subject, &opts)
            .await
            .unwrap();
        assert_eq!(
            near(&library).await,
            ["near-a1", "near-b1"],
            "the cached seed is read and the next seed asked"
        );
    }

    /// Enqueues the parent job whose id owns the storefront call reservations.
    async fn enqueue_subject_fetch(library: &LibraryStore, subject: &DiscoverSubject) -> String {
        use bookclerk_library::{EnqueueJobSpec, EnqueueOutcome, JobKind, JobPayload};

        let EnqueueOutcome::Created { id: fetch_id } = library
            .enqueue_job(EnqueueJobSpec {
                kind: JobKind::DiscoverCandidates,
                payload: JobPayload {
                    subject: Some(subject.key()),
                    ..JobPayload::default()
                },
                priority: 0,
                max_attempts: 3,
                max_pending: 10,
                run_after: None,
            })
            .await
            .unwrap()
        else {
            panic!("expected a fresh fetch");
        };
        fetch_id
    }

    #[tokio::test]
    async fn replaying_cached_deals_preserves_a_previously_saved_uncached_seed() {
        let (library, _) = two_member_library().await;
        let subject = DiscoverSubject::Operator;
        let fetch_id = enqueue_subject_fetch(&library, &subject).await;
        let plan = std::collections::BTreeMap::from([("one".into(), 2)]);
        let calls = std::sync::Arc::default();
        let mut registry = SourceRegistry::new();
        registry.register(std::sync::Arc::new(FakeStore {
            id: "one",
            instance: None,
            deals: Some(vec!["d1"]),
            calls: std::sync::Arc::clone(&calls),
            price_calls: std::sync::Arc::default(),
            related: false,
        }));

        for attempt in 1..=2 {
            if attempt == 2 {
                // A partially pooled seed answer leaves candidate rows but no
                // cached answer. Reproduce that state, keeping deals cached.
                let key = call_key("one", "deals", &[]);
                let deals = library
                    .get_discover_store_call(&key, STORE_CALL_MAX_AGE)
                    .await
                    .unwrap()
                    .unwrap();
                let cutoff = Utc::now() + chrono::Duration::hours(1);
                assert_eq!(
                    library
                        .prune_discover_store_calls(cutoff, cutoff)
                        .await
                        .unwrap(),
                    2
                );
                library
                    .put_discover_store_call(&key, "one", StoreCallKind::Daily, &deals)
                    .await
                    .unwrap();
            }
            let report = fetch_allocated_subject_candidates(
                &library,
                &registry,
                &subject,
                &RecommendOptions::default(),
                Some((Some(&fetch_id), &plan)),
            )
            .await
            .unwrap();
            assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 2);
            assert_eq!(report.stores_saved, 1);
            let rows = library.list_discover_candidates(&subject).await.unwrap();
            assert_eq!(rows.len(), 2, "attempt {attempt}");
            assert!(rows.iter().any(|row| row.listing.product_id == "d1"));
            assert!(
                rows.iter()
                    .any(|row| row.listing.product_id.starts_with("near-")
                        && row.seed_title.is_some())
            );
        }
    }

    /// A restarted subject or pinned job spends the same durable two slots.
    #[tokio::test]
    async fn five_storefronts_share_two_calls_across_retries_including_price_lookups() {
        let (library, _) = two_member_library().await;
        let subject = DiscoverSubject::Operator;
        let fetch_id = enqueue_subject_fetch(&library, &subject).await;
        let calls = std::sync::Arc::default();
        let prices = std::sync::Arc::default();
        // The first two of five stores received one slot from the parent.
        let plan = std::collections::BTreeMap::from([("a".into(), 1), ("b".into(), 1)]);
        for _attempt in 0..2 {
            for id in ["e", "b", "d", "a", "c"] {
                let mut registry = SourceRegistry::new();
                registry.register(std::sync::Arc::new(FakeStore {
                    id,
                    instance: None,
                    deals: Some(vec!["d1", "d2", "d3"]),
                    calls: std::sync::Arc::clone(&calls),
                    price_calls: std::sync::Arc::clone(&prices),
                    related: false,
                }));
                fetch_allocated_subject_candidates(
                    &library,
                    &registry,
                    &subject,
                    &RecommendOptions::default(),
                    Some((Some(&fetch_id), &plan)),
                )
                .await
                .unwrap();
            }
            assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 2);
            assert_eq!(prices.load(std::sync::atomic::Ordering::SeqCst), 0);
        }
    }

    #[tokio::test]
    async fn the_total_call_budget_is_shared_by_the_stores() {
        let subject = DiscoverSubject::Operator;
        let calls = std::sync::Arc::default();
        let mut registry = SourceRegistry::new();
        for id in ["one", "two", "three"] {
            registry.register(std::sync::Arc::new(FakeStore {
                id,
                instance: None,
                deals: Some(vec!["d1"]),
                calls: std::sync::Arc::clone(&calls),
                price_calls: std::sync::Arc::default(),
                related: false,
            }));
        }
        for (total, expected) in [(0, 0), (1, 1), (4, 4)] {
            // A fresh library each round, so no answer is cached yet.
            let (library, _) = two_member_library().await;
            calls.store(0, std::sync::atomic::Ordering::SeqCst);
            let opts = RecommendOptions {
                storefront_max_remote_calls: total,
                ..RecommendOptions::default()
            };
            fetch_subject_candidates(&library, &registry, &subject, &opts)
                .await
                .unwrap();
            assert_eq!(
                calls.load(std::sync::atomic::Ordering::SeqCst),
                expected,
                "budget {total}"
            );
        }
    }

    /// What a job cost the database: its plain reads, and the batches it
    /// sent (each one round trip).
    #[derive(Debug, Clone, Copy)]
    struct Cost {
        /// The plain reads.
        reads: bookclerk_db_testkit_store::ReadTally,
        /// The batches.
        batches: usize,
    }

    impl Cost {
        /// Every round trip: read statements and batches.
        fn round_trips(&self) -> u64 {
            self.reads.statements + u64::try_from(self.batches).unwrap()
        }
    }

    /// Runs `job` and returns what it cost `db`.
    async fn cost_of<F, T>(db: &bookclerk_db_testkit_store::TestDatabase, job: F) -> (T, Cost)
    where
        F: std::future::Future<Output = T>,
    {
        let reads = db.read_tally();
        let batches = db.batch_sizes().len();
        let out = job.await;
        let cost = Cost {
            reads: db.read_tally().since(&reads),
            batches: db.batch_sizes().len() - batches,
        };
        (out, cost)
    }

    /// A library of `works` held books in ten genres, twenty series and
    /// forty authors, each with a synopsis, behind a database that counts
    /// its round trips.
    async fn counted_library(works: usize) -> bookclerk_db_testkit_store::TestDatabase {
        let db = bookclerk_db_testkit_store::TestDatabase::open(
            bookclerk_db_testkit_store::Profile::FirstParty,
        )
        .await
        .unwrap();
        let library = db.store();
        library
            .upsert_account("audible", "acct", "us", Some("Main"), true, "audible")
            .await
            .unwrap();
        for at in 0..works {
            let mut book = bookclerk_library::NewBook::minimal(
                format!("B1{at:08}"),
                "acct",
                "us",
                format!("Book {at}"),
            );
            book.authors = Some(format!("Author {}", at % 40));
            book.narrators = Some(format!("Narrator {}", at % 15));
            book.categories = Some(format!("Genre {}", at % 10));
            book.series = Some(format!("Series {}", at % 20));
            book.series_index = Some((at / 20 + 1).to_string());
            let saved = library.upsert_book(&book).await.unwrap();
            describe(
                library,
                &saved.holding_id,
                &format!("The long blurb of book {at}. ").repeat(40),
            )
            .await;
        }
        db
    }

    /// Walks the page index rebuild to its end and records the build, as
    /// the `library_index_rebuild` job does.
    async fn build_index(library: &LibraryStore) {
        let mut after = None;
        while let Some(last) = library
            .rebuild_library_index_page(after.as_deref())
            .await
            .unwrap()
        {
            after = Some(last);
        }
        library.finish_library_index_build().await.unwrap();
    }

    /// The database cost of a subject's pass (the taste a fetch builds,
    /// the ranking, the wishlist ranking) stays within a budget, the held
    /// works' titles are read from their stored rows at a fraction of the
    /// model's cost, and a new book costs one book's reads, both when its
    /// row is refreshed and when the next taste is built.
    #[tokio::test]
    async fn a_pass_reads_the_library_within_its_budget() {
        const WORKS: usize = 300;
        let db = counted_library(WORKS).await;
        let library = db.store().clone();
        wish_for(&library, "Wished One", "B0WISH0001").await;
        let subject = DiscoverSubject::Operator;
        let registry = SourceRegistry::new();
        let opts = RecommendOptions::default();

        // Before the rows are built the titles come from the model.
        let (titles, model) = cost_of(&db, library.taste_titles()).await;
        let model_titles = titles.unwrap();
        assert_eq!(model_titles.len(), WORKS);
        build_index(&library).await;
        let (titles, rows) = cost_of(&db, library.taste_titles()).await;
        assert_eq!(
            titles.unwrap(),
            model_titles,
            "the rows hold the same titles"
        );
        eprintln!("titles from the model: {model:?}\ntitles from the rows: {rows:?}");
        assert!(
            rows.round_trips() * 3 <= model.round_trips(),
            "rows {rows:?} against the model {model:?}"
        );
        assert!(
            rows.reads.bytes * 3 <= model.reads.bytes,
            "rows {rows:?} against the model {model:?}"
        );
        // One narrow row per held work, in a few pages.
        assert!(rows.reads.rows <= u64::try_from(WORKS).unwrap());
        assert!(rows.round_trips() <= 4, "{rows:?}");
        assert!(
            rows.reads.bytes <= 2 * 1024 * u64::try_from(WORKS).unwrap(),
            "{rows:?}"
        );
        // Asked again at the same revision, the kept read answers.
        let (_, kept) = cost_of(&db, library.taste_titles()).await;
        assert_eq!(kept.reads.statements, 0, "{kept:?}");
        assert_eq!(kept.batches, 1, "only the revisions are read: {kept:?}");

        // One pass, each job as the daemon runs it.
        let (built, taste) = cost_of(&db, refresh_subject_taste(&library, &subject, &opts)).await;
        built.unwrap();
        let (ranked, ranking) =
            cost_of(&db, rank_subject_feed(&library, &registry, &subject, &opts)).await;
        assert!(ranked.unwrap().stored);
        let (queue, wishlist) = cost_of(
            &db,
            crate::recommend::rank_request_queue_taste(&library, &opts),
        )
        .await;
        assert_eq!(queue.unwrap().len(), 1);
        eprintln!("taste: {taste:?}\nranking: {ranking:?}\nwishlist: {wishlist:?}");
        for (job, cost, round_trips, rows, bytes) in [
            (
                "taste",
                taste,
                TASTE_BUDGET.0,
                TASTE_BUDGET.1,
                TASTE_BUDGET.2,
            ),
            (
                "ranking",
                ranking,
                RANKING_BUDGET.0,
                RANKING_BUDGET.1,
                RANKING_BUDGET.2,
            ),
            (
                "wishlist",
                wishlist,
                WISHLIST_BUDGET.0,
                WISHLIST_BUDGET.1,
                WISHLIST_BUDGET.2,
            ),
        ] {
            assert!(
                cost.round_trips() <= round_trips,
                "{job}: {} round trips, budget {round_trips}",
                cost.round_trips()
            );
            assert!(
                cost.reads.rows <= rows,
                "{job}: {} rows, budget {rows}",
                cost.reads.rows
            );
            assert!(
                cost.reads.bytes <= bytes,
                "{job}: {} bytes, budget {bytes}",
                cost.reads.bytes
            );
        }

        // One more book: its refresh reads that book, not the library,
        // and moves the held revision once.
        let before = library.taste_input_fence(&subject).await.unwrap();
        let mut book =
            bookclerk_library::NewBook::minimal("B1NEW00001", "acct", "us", "One More Book");
        book.authors = Some("Author 1".into());
        let saved = library.upsert_book(&book).await.unwrap();
        let work = work_of(&library, &saved.holding_id).await;
        let (refreshed, one_book) = cost_of(&db, library.refresh_library_works(&[work])).await;
        refreshed.unwrap();
        eprintln!("one book: {one_book:?}");
        assert!(
            one_book.round_trips() <= ONE_BOOK_BUDGET.0 && one_book.reads.rows <= ONE_BOOK_BUDGET.1,
            "{one_book:?}"
        );
        let after = library.taste_input_fence(&subject).await.unwrap();
        assert_eq!(after.library, before.library + 1);

        // The build after it reads that book's row, not the library's:
        // this process kept the titles and reads what changed since.
        let (titles, one_row) = cost_of(&db, library.taste_titles()).await;
        assert_eq!(titles.unwrap().len(), WORKS + 1);
        eprintln!("titles after one book: {one_row:?}");
        assert_eq!(one_row.reads.rows, 1, "{one_row:?}");
        assert!(one_row.round_trips() <= 3, "{one_row:?}");
        let (built, taste) = cost_of(&db, refresh_subject_taste(&library, &subject, &opts)).await;
        built.unwrap();
        // It also reads the taste stored before it, so bytes are held to
        // the ranking's budget.
        assert!(
            taste.round_trips() <= TASTE_BUDGET.0
                && taste.reads.rows <= TASTE_BUDGET.1
                && taste.reads.bytes <= RANKING_BUDGET.2,
            "the taste after one book: {taste:?}"
        );
    }

    /// Most round trips, rows and bytes the taste build of
    /// [`a_pass_reads_the_library_within_its_budget`] may cost, about half
    /// again what it cost when the budget was set. The held works' titles
    /// are read once before the jobs and held to a budget of their own;
    /// none of the three reads them again.
    const TASTE_BUDGET: (u64, u64, u64) = (32, 50, 16 * 1024);

    /// The same for its ranking. Judging wishes by their recording track
    /// reads each wished work's recordings and holdings, and whether a
    /// store lists each wished edition, a few round trips a pass whatever
    /// the number of wishes.
    const RANKING_BUDGET: (u64, u64, u64) = (42, 50, 64 * 1024);

    /// The same for its wishlist ranking.
    const WISHLIST_BUDGET: (u64, u64, u64) = (26, 50, 16 * 1024);

    /// Most round trips and rows the refresh of one new book may cost
    /// there.
    const ONE_BOOK_BUDGET: (u64, u64) = (50, 40);

    /// With the held works read from their stored rows, a new wish still
    /// makes the stored taste stale at once and seeds an axis: a wish is
    /// the person's evidence, counted by its own revision, and a wished
    /// work nobody holds is read with the seeds, not from the rows.
    #[tokio::test]
    async fn a_new_wish_rebuilds_a_taste_read_from_the_rows_and_seeds_an_axis() {
        let (library, _, _, _) = finished_shelf().await;
        build_index(&library).await;
        assert!(library.taste_rows_built().await.unwrap());
        let space = bookclerk_library::VectorSpace {
            model: "@embedder/topics".into(),
            revision: "r1".into(),
            packs: String::new(),
        };
        // The household's taste, which takes the household's wishes.
        let subject = DiscoverSubject::Operator;
        let opts = RecommendOptions {
            vectors: crate::embed::VectorSource::new(space.clone(), None),
            ..RecommendOptions::default()
        };
        crate::embed::embed_dirty_works(&library, &mut ThreeTopics(space.clone()), None)
            .await
            .unwrap();
        refresh_subject_taste(&library, &subject, &opts)
            .await
            .unwrap();
        let (_, before, _) = ranking_taste(&library, &subject, &opts).await.unwrap();
        let before = before.profile.unwrap();
        assert!(
            before.seeds.wanted >= 4,
            "the finished shelf: {:?}",
            before.seeds
        );
        let fence = library.taste_input_fence(&subject).await.unwrap();
        assert!(fence.held_rows_built());

        // The wish, with what its store says it is about.
        let wish = library
            .create_title_request(&bookclerk_library::NewTitleRequest {
                uuid: None,
                identity_id: None,
                title: "Dragon Rider".into(),
                authors: None,
                asin: Some("B0WISH0001".into()),
                isbn: None,
                notes: None,
                status: RequestStatus::Open,
                resolved_edition_id: None,
                cover_url: None,
            })
            .await
            .unwrap();
        library
            .upsert_title_request_sources(
                wish.id,
                &[bookclerk_library::NewTitleRequestSource {
                    source: "audible".into(),
                    product_id: "B0WISH0001".into(),
                    categories: Some("Fantasy".into()),
                    ..Default::default()
                }],
            )
            .await
            .unwrap();
        // Nobody holds the wished work: no stored row is its, and the
        // held revision stands. The evidence revision moved, which is
        // what makes the stored taste stale, with no event and no wait.
        let moved = library.taste_input_fence(&subject).await.unwrap();
        assert_eq!(moved.library, fence.library);
        assert!(moved.evidence > fence.evidence);
        assert!(!moved.same_decisions(&fence));
        assert!(library
            .taste_titles()
            .await
            .unwrap()
            .iter()
            .all(|title| title.work_id != wish.work_id));

        crate::embed::embed_dirty_works(&library, &mut ThreeTopics(space.clone()), None)
            .await
            .unwrap();
        let (_, rebuilt, _) = ranking_taste(&library, &subject, &opts).await.unwrap();
        let profile = rebuilt.profile.unwrap();
        assert_eq!(profile.seeds.wanted, before.seeds.wanted + 1);
        let wished = profile
            .axes
            .iter()
            .flat_map(|axis| &axis.members)
            .find(|member| member.work_id == wish.work_id)
            .expect("the wish is a member of an axis");
        assert_eq!(wished.evidence, [crate::taste_profile::Evidence::Wished]);
        assert!(rebuilt.scores.seed_work_ids.contains(&wish.work_id));
    }
    /// A storefront double that sells audiobooks and publishes one feed,
    /// `top`: nine audiobooks ranked 1 to 9, the ninth listed first in its
    /// answer to show the host keeps the ranks, plus a print edition.
    struct FeedStore {
        /// `listFeeds` calls made.
        listed: std::sync::Arc<std::sync::atomic::AtomicUsize>,
        /// `readFeed` calls made.
        read: std::sync::Arc<std::sync::atomic::AtomicUsize>,
        /// Every page names a next one.
        endless: bool,
        /// `listFeeds` names no feed.
        no_feeds: bool,
        /// `readFeed` answers the list with no entries.
        emptied: std::sync::Arc<std::sync::atomic::AtomicBool>,
        /// `readFeed` fails every page after the first, and a genre search
        /// answers one title (another call that succeeds); otherwise the
        /// search answers nothing.
        fail_later_pages: bool,
        /// The refresh interval the feed declares, in hours.
        refresh_hours: Option<u32>,
        /// `listFeeds` also names a second feed, `next`, with the same
        /// entries.
        second_feed: bool,
    }

    #[async_trait::async_trait]
    impl ContentSource for FeedStore {
        fn id(&self) -> &str {
            "lists"
        }

        fn plugin_key(&self) -> &str {
            "test:lists"
        }

        fn portal_auth_mode(&self) -> bookclerk_source::PortalAuthMode {
            bookclerk_source::PortalAuthMode::Password
        }

        fn portal_brand(&self) -> bookclerk_source::SourceBrand {
            bookclerk_source::SourceBrand {
                id: "lists",
                name: "Lists",
                bg: "#000000",
                fg: "#ffffff",
                accent: "#000000",
                icon_url: "",
            }
        }

        async fn login(
            &self,
            _scope: &bookclerk_library::SourceScope,
            _opts: bookclerk_source::LoginOptions,
        ) -> bookclerk_source::Result<bookclerk_source::SourceAccount> {
            Err(bookclerk_source::SourceError::api("no sign-in"))
        }

        async fn list_accounts(
            &self,
            _scope: &bookclerk_library::SourceScope,
        ) -> bookclerk_source::Result<Vec<bookclerk_source::SourceAccount>> {
            Ok(Vec::new())
        }

        async fn scan(
            &self,
            _scope: &bookclerk_library::SourceScope,
            _opts: bookclerk_source::ScanOptions,
        ) -> bookclerk_source::Result<bookclerk_source::ScanSummary> {
            Ok(bookclerk_source::ScanSummary::default())
        }

        async fn fetch_title(
            &self,
            _scope: &bookclerk_library::SourceScope,
            _account_id: &str,
            _title_id: &str,
            _opts: &bookclerk_source::FetchOptions,
        ) -> bookclerk_source::Result<bookclerk_source::SourceFetch> {
            Err(bookclerk_source::SourceError::api("unused"))
        }

        fn answers_feeds(&self) -> bool {
            true
        }

        async fn search_catalog(
            &self,
            _opts: &CatalogSearchOpts,
        ) -> bookclerk_source::Result<Vec<CatalogHit>> {
            if !self.fail_later_pages {
                return Ok(Vec::new());
            }
            Ok(vec![CatalogHit {
                product_id: "found".into(),
                title: "Found by genre".into(),
                work_kind: bookclerk_source::records::WorkKind::Book,
                expression_kind: bookclerk_source::records::ExpressionKind::Narration,
                media_kind: bookclerk_source::records::MediaKind::Audio,
                ..CatalogHit::default()
            }])
        }

        async fn list_feeds(
            &self,
        ) -> bookclerk_source::Result<Vec<bookclerk_plugin_abi::FeedDescriptor>> {
            self.listed
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if self.no_feeds {
                return Ok(Vec::new());
            }
            let feed = |id: &str, title: &str| bookclerk_plugin_abi::FeedDescriptor {
                feed_id: id.into(),
                title: title.into(),
                kind: bookclerk_plugin_abi::FeedKind::Bestseller,
                refresh_every_hours: self.refresh_hours,
                attribution: bookclerk_plugin_abi::FeedAttribution {
                    label: "The Lists".into(),
                    url: None,
                },
                ..Default::default()
            };
            let mut feeds = vec![feed("top", "Top listens")];
            if self.second_feed {
                feeds.push(feed("next", "Next listens"));
            }
            Ok(feeds)
        }

        async fn read_feed(
            &self,
            query: &bookclerk_source::FeedQuery,
        ) -> bookclerk_source::Result<Option<bookclerk_source::FeedHits>> {
            self.read.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            assert!(query.feed_id == "top" || (self.second_feed && query.feed_id == "next"));
            if self.fail_later_pages && !query.cursor.is_empty() {
                return Err(bookclerk_source::SourceError::api("page two failed"));
            }
            let hit = |n: u32, media_kind| bookclerk_source::FeedHit {
                rank: n,
                previous_rank: None,
                weeks_on_list: None,
                hit: CatalogHit {
                    product_id: format!("t{n}"),
                    title: format!("Listed {n}"),
                    work_kind: bookclerk_source::records::WorkKind::Book,
                    expression_kind: bookclerk_source::records::ExpressionKind::Narration,
                    media_kind,
                    ..CatalogHit::default()
                },
            };
            let audio = bookclerk_source::records::MediaKind::Audio;
            let mut entries: Vec<_> = (1..=9).map(|n| hit(n, audio)).collect();
            // The print entry is a work recommendation: it names its ISBN
            // and author.
            let mut print = hit(10, bookclerk_source::records::MediaKind::Print);
            print.hit.expression_kind = bookclerk_source::records::ExpressionKind::Text;
            print.hit.identifiers = vec![bookclerk_source::records::Identifier {
                scheme: bookclerk_source::records::IdentifierScheme::Isbn,
                value: "978-0-593-13520-4".into(),
                marketplace: None,
            }];
            print.hit.credits = bookclerk_source::records::credit(
                "Andy Weir",
                bookclerk_source::records::CreditRole::Author,
            )
            .into_iter()
            .collect();
            entries.push(print);
            if self.emptied.load(std::sync::atomic::Ordering::SeqCst) {
                entries.clear();
            }
            Ok(Some(bookclerk_source::FeedHits {
                list_date: Some("2026-12-06".into()),
                entries,
                next_cursor: self.endless.then(|| format!("{}+", query.cursor)),
            }))
        }
    }

    #[tokio::test]
    async fn the_cli_candidate_path_reads_feeds_instead_of_deals() {
        let read = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let mut registry = SourceRegistry::new();
        registry.register(std::sync::Arc::new(FeedStore {
            listed: std::sync::Arc::default(),
            read: read.clone(),
            endless: false,
            no_feeds: false,
            emptied: std::sync::Arc::default(),
            fail_later_pages: false,
            refresh_hours: None,
            second_feed: false,
        }));
        let none = HashSet::new();
        let mut feeds = Vec::new();
        let candidates = crate::candidates::gather_storefront_candidates(
            &registry,
            &[],
            &none,
            &none,
            &none,
            &crate::candidates::CandidateFetchOptions::default(),
            &mut feeds,
        )
        .await
        .unwrap();
        // Nine audio entries; the print one is no candidate.
        assert_eq!(candidates.len(), 9);
        assert!(candidates.iter().all(|c| c.origin == "on Top listens"));
        assert_eq!(feeds.len(), 1);
        assert_eq!(feeds[0].id, "feed:lists:top");
        assert_eq!(feeds[0].subtitle.as_deref(), Some("The Lists"));
        assert_eq!(feeds[0].ranks.get(&("lists".into(), "t3".into())), Some(&3));
        assert_eq!(read.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn the_cli_candidate_path_follows_feed_pages_within_its_budget() {
        let gather = |fail_later_pages: bool,
                      max_remote_calls: usize,
                      read: std::sync::Arc<std::sync::atomic::AtomicUsize>| async move {
            let mut registry = SourceRegistry::new();
            registry.register(std::sync::Arc::new(FeedStore {
                listed: std::sync::Arc::default(),
                read,
                endless: true,
                no_feeds: false,
                emptied: std::sync::Arc::default(),
                fail_later_pages,
                refresh_hours: None,
                second_feed: false,
            }));
            let none = HashSet::new();
            let mut feeds = Vec::new();
            crate::candidates::gather_storefront_candidates(
                &registry,
                &[],
                &none,
                &none,
                &none,
                &crate::candidates::CandidateFetchOptions {
                    max_remote_calls,
                    ..crate::candidates::CandidateFetchOptions::default()
                },
                &mut feeds,
            )
            .await
            .unwrap();
            feeds
        };
        let read = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let feeds = gather(false, 3, read.clone()).await;
        // listFeeds, then two pages: the budget of three calls ends it
        // with a cursor left, so the prefix is not shown.
        assert_eq!(read.load(std::sync::atomic::Ordering::SeqCst), 2);
        assert!(feeds.is_empty(), "a list the budget stopped is not shown");
        let read = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let feeds = gather(false, 100, read.clone()).await;
        // The page cap ends every read, the daemon's too.
        assert_eq!(
            read.load(std::sync::atomic::Ordering::SeqCst),
            FEED_MAX_PAGES
        );
        assert_eq!(feeds.len(), 1);
        let read = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let feeds = gather(true, 100, read.clone()).await;
        assert_eq!(read.load(std::sync::atomic::Ordering::SeqCst), 2);
        assert!(feeds.is_empty(), "a list read only in part is not shown");
    }

    #[test]
    fn feed_rows_read_across_a_new_list_are_no_list() {
        let at = |h: i64| Utc::now() - chrono::Duration::hours(h);
        let (old, new) = (at(30), at(1));
        let row = |listed_at| bookclerk_library::StoreFeed {
            store_key: "s".into(),
            source: "s".into(),
            plugin_key: "s".into(),
            marketplace: "us".into(),
            feed_id: "f".into(),
            title: "F".into(),
            subtitle: None,
            kind: "bestseller".into(),
            attribution_label: "L".into(),
            attribution_url: None,
            refresh_hours: None,
            call_key: "k".into(),
            listed_at,
        };
        assert!(feed_rows_are_one_list(
            Some(old),
            &[row(old), row(old)],
            Some(old)
        ));
        assert!(
            feed_rows_are_one_list(Some(new), &[], Some(new)),
            "an empty list"
        );
        assert!(feed_rows_are_one_list(None, &[], None), "never listed");
        // A page of the old list, then one of the new.
        assert!(!feed_rows_are_one_list(
            Some(old),
            &[row(old), row(new)],
            Some(new)
        ));
        // Old rows only, but the list was replaced before the last page.
        assert!(!feed_rows_are_one_list(Some(old), &[row(old)], Some(new)));
        // Old rows under the new list's time.
        assert!(!feed_rows_are_one_list(Some(new), &[row(old)], Some(new)));
    }

    #[test]
    fn a_feed_stays_fresh_for_the_interval_it_declared() {
        let mut feed = bookclerk_library::StoreFeed {
            store_key: "s".into(),
            source: "s".into(),
            plugin_key: "s".into(),
            marketplace: "us".into(),
            feed_id: "weekly".into(),
            title: "Weekly".into(),
            subtitle: None,
            kind: "bestseller".into(),
            attribution_label: "L".into(),
            attribution_url: None,
            refresh_hours: Some(168),
            call_key: "k".into(),
            listed_at: Utc::now(),
        };
        assert_eq!(feed_refresh_age(&feed), chrono::Duration::hours(168));
        assert_eq!(feed_shelf_age(&feed), chrono::Duration::hours(216));
        feed.refresh_hours = Some(2);
        assert_eq!(
            feed_refresh_age(&feed),
            chrono::Duration::hours(24),
            "never under a day"
        );
        feed.refresh_hours = Some(100_000);
        assert_eq!(
            feed_refresh_age(&feed),
            chrono::Duration::hours(720),
            "capped at 30 days"
        );
        feed.refresh_hours = None;
        assert_eq!(feed_shelf_age(&feed), chrono::Duration::hours(72));
    }

    /// A catalog-only storefront's list of books of one carrier: every page
    /// carries a full entry cap of entries with ISBNs, and a cursor to more.
    struct ListStore(bookclerk_source::records::MediaKind);

    #[async_trait::async_trait]
    impl ContentSource for ListStore {
        fn id(&self) -> &str {
            "lists"
        }

        fn plugin_key(&self) -> &str {
            "test:lists"
        }

        fn portal_auth_mode(&self) -> bookclerk_source::PortalAuthMode {
            bookclerk_source::PortalAuthMode::None
        }

        fn portal_brand(&self) -> bookclerk_source::SourceBrand {
            bookclerk_source::SourceBrand {
                id: "lists",
                name: "Lists",
                bg: "#000000",
                fg: "#ffffff",
                accent: "#000000",
                icon_url: "",
            }
        }

        async fn login(
            &self,
            _scope: &bookclerk_library::SourceScope,
            _opts: bookclerk_source::LoginOptions,
        ) -> bookclerk_source::Result<bookclerk_source::SourceAccount> {
            Err(bookclerk_source::SourceError::api("no sign-in"))
        }

        async fn list_accounts(
            &self,
            _scope: &bookclerk_library::SourceScope,
        ) -> bookclerk_source::Result<Vec<bookclerk_source::SourceAccount>> {
            Ok(Vec::new())
        }

        async fn scan(
            &self,
            _scope: &bookclerk_library::SourceScope,
            _opts: bookclerk_source::ScanOptions,
        ) -> bookclerk_source::Result<bookclerk_source::ScanSummary> {
            Ok(bookclerk_source::ScanSummary::default())
        }

        async fn fetch_title(
            &self,
            _scope: &bookclerk_library::SourceScope,
            _account_id: &str,
            _title_id: &str,
            _opts: &bookclerk_source::FetchOptions,
        ) -> bookclerk_source::Result<bookclerk_source::SourceFetch> {
            Err(bookclerk_source::SourceError::api("unused"))
        }

        fn answers_feeds(&self) -> bool {
            true
        }

        async fn read_feed(
            &self,
            _query: &bookclerk_source::FeedQuery,
        ) -> bookclerk_source::Result<Option<bookclerk_source::FeedHits>> {
            let entries = (1..=u32::try_from(FEED_MAX_ENTRIES).unwrap())
                .map(|n| bookclerk_source::FeedHit {
                    rank: n,
                    previous_rank: None,
                    weeks_on_list: None,
                    hit: CatalogHit {
                        product_id: format!("p{n}"),
                        title: format!("Listed {n}"),
                        work_kind: bookclerk_source::records::WorkKind::Book,
                        expression_kind: bookclerk_source::records::ExpressionKind::Text,
                        media_kind: self.0,
                        identifiers: vec![bookclerk_source::records::Identifier {
                            scheme: bookclerk_source::records::IdentifierScheme::Isbn,
                            value: format!("978{n:010}"),
                            marketplace: None,
                        }],
                        ..CatalogHit::default()
                    },
                })
                .collect();
            Ok(Some(bookclerk_source::FeedHits {
                list_date: Some("2026-12-06".into()),
                entries,
                next_cursor: Some("more".into()),
            }))
        }
    }

    /// Reads one page of a [`ListStore`] list of `media_kind` books.
    async fn read_list_of(media_kind: bookclerk_source::records::MediaKind) -> FeedRead {
        let (library, _) = two_member_library().await;
        let feed = bookclerk_library::StoreFeed {
            store_key: "test:lists".into(),
            source: "lists".into(),
            plugin_key: "test:lists".into(),
            marketplace: "us".into(),
            feed_id: "top".into(),
            title: "Top reads".into(),
            subtitle: None,
            kind: "bestseller".into(),
            attribution_label: "The Lists".into(),
            attribution_url: None,
            refresh_hours: None,
            call_key: "k".into(),
            listed_at: Utc::now(),
        };
        let pages = std::sync::atomic::AtomicUsize::new(0);
        read_feed_hits(
            &library,
            None,
            &ListStore(media_kind),
            &feed,
            1,
            std::time::Instant::now() + std::time::Duration::from_secs(60),
            &pages,
        )
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn a_print_list_reaching_the_entry_cap_is_read_in_full() {
        let feed_read = read_list_of(bookclerk_source::records::MediaKind::Print).await;
        assert!(feed_read.hits.is_empty());
        assert_eq!(feed_read.works.len(), FEED_MAX_ENTRIES);
        assert!(
            feed_read.finished,
            "the entry cap ends the read, cursor or not"
        );
    }

    #[tokio::test]
    async fn a_catalog_only_stores_audiobook_chart_becomes_work_recommendations() {
        // The store sells nothing, so no entry is a purchase candidate:
        // every one is placed under its work by its ISBN instead.
        let feed_read = read_list_of(bookclerk_source::records::MediaKind::Audio).await;
        assert!(feed_read.hits.is_empty());
        assert_eq!(feed_read.works.len(), FEED_MAX_ENTRIES);
        assert_eq!(feed_read.works[0].isbn, "9780000000001");
        assert_eq!(feed_read.works[0].rank, 1);
    }

    #[tokio::test]
    async fn a_feed_reads_no_more_pages_than_it_has_room_for() {
        let (library, _) = two_member_library().await;
        let read = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let store = FeedStore {
            listed: std::sync::Arc::default(),
            read: read.clone(),
            endless: true,
            no_feeds: false,
            emptied: std::sync::Arc::default(),
            fail_later_pages: false,
            refresh_hours: None,
            second_feed: false,
        };
        let feed = bookclerk_library::StoreFeed {
            store_key: "test:lists".into(),
            source: "lists".into(),
            plugin_key: "test:lists".into(),
            marketplace: "us".into(),
            feed_id: "top".into(),
            title: "Top listens".into(),
            subtitle: None,
            kind: "bestseller".into(),
            attribution_label: "The Lists".into(),
            attribution_url: None,
            refresh_hours: None,
            call_key: "k".into(),
            listed_at: Utc::now(),
        };
        let pages = std::sync::atomic::AtomicUsize::new(0);
        let feed_read = read_feed_hits(
            &library,
            None,
            &store,
            &feed,
            2,
            std::time::Instant::now() + std::time::Duration::from_secs(60),
            &pages,
        )
        .await
        .unwrap();
        assert_eq!(pages.load(std::sync::atomic::Ordering::Relaxed), 2);
        assert_eq!(read.load(std::sync::atomic::Ordering::SeqCst), 2);
        assert_eq!(feed_read.hits.len(), 18, "nine audio entries a page");
        assert!(!feed_read.finished, "the page budget stopped it");
        let pages = std::sync::atomic::AtomicUsize::new(0);
        let feed_read = read_feed_hits(
            &library,
            None,
            &store,
            &feed,
            99,
            std::time::Instant::now() + std::time::Duration::from_secs(60),
            &pages,
        )
        .await
        .unwrap();
        assert!(
            feed_read.finished,
            "the page cap ends every read, as the entry cap does"
        );
        let pages = std::sync::atomic::AtomicUsize::new(0);
        let feed_read = read_feed_hits(
            &library,
            None,
            &store,
            &feed,
            99,
            std::time::Instant::now(),
            &pages,
        )
        .await
        .unwrap();
        assert_eq!(
            pages.load(std::sync::atomic::Ordering::Relaxed),
            0,
            "a spent deadline stops before the first page"
        );
        assert!(!feed_read.finished);
        let pages = std::sync::atomic::AtomicUsize::new(0);
        read_feed_hits(
            &library,
            None,
            &store,
            &feed,
            99,
            std::time::Instant::now() + std::time::Duration::from_secs(60),
            &pages,
        )
        .await
        .unwrap();
        assert_eq!(
            pages.load(std::sync::atomic::Ordering::Relaxed),
            FEED_MAX_PAGES
        );
    }

    #[tokio::test]
    async fn a_store_feed_becomes_a_shelf_in_list_rank_order() {
        let (library, alice) = two_member_library().await;
        let subject = DiscoverSubject::User(alice.user_id.unwrap());
        let listed = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let read = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let mut registry = SourceRegistry::new();
        registry.register(std::sync::Arc::new(FeedStore {
            listed: listed.clone(),
            read: read.clone(),
            endless: false,
            no_feeds: false,
            emptied: std::sync::Arc::default(),
            fail_later_pages: false,
            refresh_hours: None,
            second_feed: false,
        }));
        let opts = RecommendOptions::default();
        fetch_subject_candidates(&library, &registry, &subject, &opts)
            .await
            .unwrap();
        let feeds = library.store_feeds(&opts.region).await.unwrap();
        assert_eq!(feeds.len(), 1);
        assert_eq!(feeds[0].title, "Top listens");
        assert_eq!(feeds[0].kind, "bestseller");
        // The print edition is no candidate.
        let stored = library.list_discover_candidates(&subject).await.unwrap();
        assert_eq!(stored.len(), 9);
        assert!(stored.iter().all(|c| c.origin == "on Top listens"));

        rank_subject_feed(&library, &registry, &subject, &opts)
            .await
            .unwrap();
        let shown =
            stored_subject_feed(&library, &subject, &[], &FeedWindow::Rows(usize::MAX), None)
                .await
                .unwrap()
                .unwrap();
        let shelf = shown
            .feed
            .shelves
            .iter()
            .find(|s| s.id == "feed:lists:top")
            .expect("the feed has a shelf");
        assert_eq!(shelf.title, "Top listens");
        assert_eq!(shelf.subtitle.as_deref(), Some("The Lists"));
        let titles: Vec<&str> = shelf.items.iter().map(|c| c.title.as_str()).collect();
        let want: Vec<String> = (1..=9).map(|n| format!("Listed {n}")).collect();
        assert_eq!(titles, want);

        // A second fetch the same day asks the store nothing.
        fetch_subject_candidates(&library, &registry, &subject, &opts)
            .await
            .unwrap();
        assert_eq!(listed.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(read.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    /// A store that looks any ISBN up and sells one audio edition,
    /// `9781713630296`.
    struct IsbnStore {
        /// `catalogDetailByIsbn` calls made.
        asked: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    }

    #[async_trait::async_trait]
    impl ContentSource for IsbnStore {
        fn id(&self) -> &str {
            "isbns"
        }

        fn plugin_key(&self) -> &str {
            "test:isbns"
        }

        fn portal_auth_mode(&self) -> bookclerk_source::PortalAuthMode {
            bookclerk_source::PortalAuthMode::None
        }

        fn portal_brand(&self) -> bookclerk_source::SourceBrand {
            bookclerk_source::SourceBrand {
                id: "isbns",
                name: "ISBNs",
                bg: "#000000",
                fg: "#ffffff",
                accent: "#000000",
                icon_url: "",
            }
        }

        async fn login(
            &self,
            _scope: &bookclerk_library::SourceScope,
            _opts: bookclerk_source::LoginOptions,
        ) -> bookclerk_source::Result<bookclerk_source::SourceAccount> {
            Err(bookclerk_source::SourceError::api("no sign-in"))
        }

        async fn list_accounts(
            &self,
            _scope: &bookclerk_library::SourceScope,
        ) -> bookclerk_source::Result<Vec<bookclerk_source::SourceAccount>> {
            Ok(Vec::new())
        }

        async fn scan(
            &self,
            _scope: &bookclerk_library::SourceScope,
            _opts: bookclerk_source::ScanOptions,
        ) -> bookclerk_source::Result<bookclerk_source::ScanSummary> {
            Ok(bookclerk_source::ScanSummary::default())
        }

        async fn fetch_title(
            &self,
            _scope: &bookclerk_library::SourceScope,
            _account_id: &str,
            _title_id: &str,
            _opts: &bookclerk_source::FetchOptions,
        ) -> bookclerk_source::Result<bookclerk_source::SourceFetch> {
            Err(bookclerk_source::SourceError::api("unused"))
        }

        fn answers_catalog_detail_by_isbn(&self) -> bool {
            true
        }

        async fn catalog_detail_by_isbn(
            &self,
            isbn: &str,
        ) -> bookclerk_source::Result<Option<CatalogHit>> {
            self.asked.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok((isbn == "9781713630296").then(|| CatalogHit {
                product_id: isbn.into(),
                title: "Project Hail Mary".into(),
                work_kind: bookclerk_source::records::WorkKind::Book,
                expression_kind: bookclerk_source::records::ExpressionKind::Narration,
                media_kind: bookclerk_source::records::MediaKind::Audio,
                identifiers: vec![bookclerk_source::records::Identifier {
                    scheme: bookclerk_source::records::IdentifierScheme::Isbn,
                    value: isbn.into(),
                    marketplace: None,
                }],
                ..CatalogHit::default()
            }))
        }
    }

    #[tokio::test]
    async fn a_print_entry_ranks_its_audio_edition_from_an_isbn_store() {
        let (library, alice) = two_member_library().await;
        let subject = DiscoverSubject::User(alice.user_id.unwrap());
        let asked = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let mut registry = SourceRegistry::new();
        registry.register(std::sync::Arc::new(FeedStore {
            listed: std::sync::Arc::default(),
            read: std::sync::Arc::default(),
            endless: false,
            no_feeds: false,
            emptied: std::sync::Arc::default(),
            fail_later_pages: false,
            refresh_hours: None,
            second_feed: false,
        }));
        registry.register(std::sync::Arc::new(IsbnStore {
            asked: asked.clone(),
        }));
        let opts = RecommendOptions::default();
        fetch_subject_candidates(&library, &registry, &subject, &opts)
            .await
            .unwrap();
        // The print entry is recorded and its ISBN queued; nothing is asked
        // of the ISBN store before the lookup placed it.
        let feeds = library.store_feeds(&opts.region).await.unwrap();
        let works = library
            .store_feed_works(&[feeds[0].call_key.clone()])
            .await
            .unwrap();
        assert_eq!(works.len(), 1);
        assert_eq!(works[0].entry.isbn, "9780593135204");
        assert_eq!(works[0].entry.rank, 10);
        assert_eq!(works[0].entry.authors.as_deref(), Some("Andy Weir"));
        assert_eq!(asked.load(std::sync::atomic::Ordering::SeqCst), 0);

        let now = Utc::now();
        let due = library.edition_lookups_due(now, 10).await.unwrap();
        assert_eq!(due.len(), 1);
        library
            .finish_edition_lookups(
                &[(
                    due[0].clone(),
                    bookclerk_library::EditionLookupOutcome::Placed {
                        work_id: "work-elsewhere".into(),
                        audio_isbns: vec!["9781713630296".into(), "9781111111111".into()],
                    },
                )],
                now,
            )
            .await
            .unwrap();
        fetch_subject_candidates(&library, &registry, &subject, &opts)
            .await
            .unwrap();
        assert_eq!(asked.load(std::sync::atomic::Ordering::SeqCst), 2);
        let stored = library.list_discover_candidates(&subject).await.unwrap();
        let found = stored
            .iter()
            .find(|c| c.source == "isbns")
            .expect("the ISBN store's audio edition is a candidate");
        assert_eq!(found.origin, "on Top listens");

        rank_subject_feed(&library, &registry, &subject, &opts)
            .await
            .unwrap();
        let shown =
            stored_subject_feed(&library, &subject, &[], &FeedWindow::Rows(usize::MAX), None)
                .await
                .unwrap()
                .unwrap();
        let shelf = shown
            .feed
            .shelves
            .iter()
            .find(|s| s.id == "feed:lists:top")
            .expect("the feed has a shelf");
        let titles: Vec<&str> = shelf.items.iter().map(|c| c.title.as_str()).collect();
        assert_eq!(titles.len(), 10, "{titles:?}");
        assert_eq!(titles[9], "Project Hail Mary");

        // Both answers are kept, the empty one too: a third fetch asks the
        // ISBN store nothing.
        fetch_subject_candidates(&library, &registry, &subject, &opts)
            .await
            .unwrap();
        assert_eq!(asked.load(std::sync::atomic::Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn later_fetches_ask_an_isbn_store_about_the_rest_of_a_feed() {
        let (library, alice) = two_member_library().await;
        let subject = DiscoverSubject::User(alice.user_id.unwrap());
        let asked = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let mut registry = SourceRegistry::new();
        registry.register(std::sync::Arc::new(FeedStore {
            listed: std::sync::Arc::default(),
            read: std::sync::Arc::default(),
            endless: false,
            no_feeds: false,
            emptied: std::sync::Arc::default(),
            fail_later_pages: false,
            refresh_hours: None,
            second_feed: false,
        }));
        registry.register(std::sync::Arc::new(IsbnStore {
            asked: asked.clone(),
        }));
        let opts = RecommendOptions::default();
        fetch_subject_candidates(&library, &registry, &subject, &opts)
            .await
            .unwrap();
        // The one edition the store sells is the last asked about, past
        // the first fetch's calls.
        let now = Utc::now();
        let due = library.edition_lookups_due(now, 10).await.unwrap();
        let mut audio_isbns: Vec<String> = (0..15).map(|n| format!("97811111111{n:02}")).collect();
        audio_isbns.push("9781713630296".into());
        let keys: Vec<String> = audio_isbns
            .iter()
            .map(|isbn| call_key("test:isbns", "isbn", &[isbn, &opts.region]))
            .collect();
        library
            .finish_edition_lookups(
                &[(
                    due[0].clone(),
                    bookclerk_library::EditionLookupOutcome::Placed {
                        work_id: "work-elsewhere".into(),
                        audio_isbns,
                    },
                )],
                now,
            )
            .await
            .unwrap();
        for (day, total) in [(1, FEED_ISBN_CALLS), (2, 16), (3, 16), (4, 28)] {
            fetch_subject_candidates(&library, &registry, &subject, &opts)
                .await
                .unwrap();
            assert_eq!(
                asked.load(std::sync::atomic::Ordering::SeqCst),
                total,
                "day {day}"
            );
            let found = library
                .list_discover_candidates(&subject)
                .await
                .unwrap()
                .into_iter()
                .any(|c| c.source == "isbns" && c.origin == "on Top listens");
            assert_eq!(found, day >= 2, "day {day}");
            // A day passes: every answer is a day older, and the job prunes.
            for key in &keys {
                if library
                    .get_discover_store_call(key, ISBN_ANSWER_MAX_AGE)
                    .await
                    .unwrap()
                    .is_some()
                {
                    library
                        .backdate_discover_store_call_for_test(
                            key,
                            now - chrono::Duration::days(day),
                        )
                        .await;
                }
            }
            library
                .prune_discover_store_calls(now - STORE_CALL_MAX_AGE, now - FEED_CALL_MAX_AGE)
                .await
                .unwrap();
        }
        // On day 4 the ISBNs it did not sell three days before were asked
        // about again, as many as one fetch may.
        //
        // Answers of earlier days are found, but only an answer the store
        // gives now lets them replace the saved candidates: a plugin's
        // failed call reads as an empty answer.
        let plan = FetchPlan {
            seeds: &[],
            taste_genres: &[],
            starter_genres: &[],
            region: &opts.region,
            budget: 5,
            allowance: None,
            exclude_series_sets: false,
            followed: None,
        };
        let store = IsbnStore {
            asked: asked.clone(),
        };
        let fetched = fetch_one_store(&library, &store, &plan).await;
        assert_eq!(fetched.candidates.len(), 1);
        assert!(fetched.answered && !fetched.complete);
    }

    #[test]
    fn an_isbn_answer_is_kept_as_long_as_it_is_reused() {
        assert!(ISBN_ANSWER_MAX_AGE < FEED_CALL_MAX_AGE);
        // Every ISBN is asked about before the first answer runs out.
        let fetches = i64::try_from(FEED_ISBN_MAX.div_ceil(FEED_ISBN_CALLS)).unwrap();
        assert!(chrono::Duration::days(fetches) < ISBN_ANSWER_MAX_AGE);
    }

    #[test]
    fn a_print_entry_without_an_isbn_is_no_work_recommendation() {
        let hit = CatalogHit {
            title: "No ISBN".into(),
            media_kind: bookclerk_source::records::MediaKind::Print,
            ..CatalogHit::default()
        };
        assert_eq!(feed_work(0, 1, &hit), None);
        let blank = CatalogHit {
            title: " ".into(),
            identifiers: vec![bookclerk_source::records::Identifier {
                scheme: bookclerk_source::records::IdentifierScheme::Isbn,
                value: "9780593135204".into(),
                marketplace: None,
            }],
            ..CatalogHit::default()
        };
        assert_eq!(feed_work(0, 1, &blank), None);
    }

    #[tokio::test]
    async fn a_store_that_names_no_feeds_is_not_asked_again_the_same_day() {
        let (library, alice) = two_member_library().await;
        let subject = DiscoverSubject::User(alice.user_id.unwrap());
        let listed = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let mut registry = SourceRegistry::new();
        registry.register(std::sync::Arc::new(FeedStore {
            listed: listed.clone(),
            read: std::sync::Arc::default(),
            endless: false,
            no_feeds: true,
            emptied: std::sync::Arc::default(),
            fail_later_pages: false,
            refresh_hours: None,
            second_feed: false,
        }));
        let opts = RecommendOptions::default();
        for _ in 0..2 {
            fetch_subject_candidates(&library, &registry, &subject, &opts)
                .await
                .unwrap();
        }
        assert_eq!(listed.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert!(library.store_feeds(&opts.region).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_feed_answered_empty_drops_its_old_entries() {
        let (library, alice) = two_member_library().await;
        let subject = DiscoverSubject::User(alice.user_id.unwrap());
        let emptied = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let mut registry = SourceRegistry::new();
        registry.register(std::sync::Arc::new(FeedStore {
            listed: std::sync::Arc::default(),
            read: std::sync::Arc::default(),
            endless: false,
            no_feeds: false,
            emptied: emptied.clone(),
            fail_later_pages: false,
            refresh_hours: None,
            second_feed: false,
        }));
        let opts = RecommendOptions::default();
        fetch_subject_candidates(&library, &registry, &subject, &opts)
            .await
            .unwrap();
        let feeds = library.store_feeds(&opts.region).await.unwrap();
        let key = feeds[0].call_key.clone();
        let day = chrono::Duration::hours(24);
        let cached = library.get_discover_store_call(&key, day).await.unwrap();
        assert_eq!(cached.map(|hits| hits.len()), Some(9));

        // The list has a shelf before the store empties it.
        let has_shelf = || async {
            rank_subject_feed(&library, &registry, &subject, &opts)
                .await
                .unwrap();
            stored_subject_feed(&library, &subject, &[], &FeedWindow::Rows(usize::MAX), None)
                .await
                .unwrap()
                .unwrap()
                .feed
                .shelves
                .iter()
                .any(|s| s.id == "feed:lists:top")
        };
        assert!(has_shelf().await, "the list has a shelf");

        // The store empties the list; the next read stores it empty.
        emptied.store(true, std::sync::atomic::Ordering::SeqCst);
        // The cached answer is due for a refresh, as a day later, but
        // still within the shelf's grace: only the empty answer removes it.
        library
            .backdate_discover_store_call_for_test(&key, Utc::now() - chrono::Duration::hours(25))
            .await;
        let store = FeedStore {
            listed: std::sync::Arc::default(),
            read: std::sync::Arc::default(),
            endless: false,
            no_feeds: false,
            emptied: emptied.clone(),
            fail_later_pages: false,
            refresh_hours: None,
            second_feed: false,
        };
        let pages = std::sync::atomic::AtomicUsize::new(0);
        let feed_read = read_feed_hits(
            &library,
            None,
            &store,
            &feeds[0],
            1,
            std::time::Instant::now() + std::time::Duration::from_secs(60),
            &pages,
        )
        .await
        .unwrap();
        assert!(feed_read.hits.is_empty());
        assert!(feed_read.finished);
        fetch_subject_candidates(&library, &registry, &subject, &opts)
            .await
            .unwrap();
        let cached = library.get_discover_store_call(&key, day).await.unwrap();
        assert_eq!(cached.map(|hits| hits.len()), Some(0));
        assert!(!has_shelf().await, "the emptied list has no shelf");
    }
    #[tokio::test]
    async fn a_feed_read_stopped_before_its_end_keeps_the_old_answer() {
        // An empty prefix must not clear the list, and a non-empty one must
        // not replace it as the whole list for the refresh interval.
        for empty_prefix in [true, false] {
            let (library, alice) = two_member_library().await;
            let subject = DiscoverSubject::User(alice.user_id.unwrap());
            let emptied = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let store = |endless| FeedStore {
                listed: std::sync::Arc::default(),
                read: std::sync::Arc::default(),
                endless,
                no_feeds: false,
                emptied: emptied.clone(),
                fail_later_pages: false,
                refresh_hours: None,
                second_feed: false,
            };
            let mut registry = SourceRegistry::new();
            registry.register(std::sync::Arc::new(store(false)));
            let opts = RecommendOptions::default();
            fetch_subject_candidates(&library, &registry, &subject, &opts)
                .await
                .unwrap();
            let feeds = library.store_feeds(&opts.region).await.unwrap();
            let key = feeds[0].call_key.clone();

            // Every page now names a next one, and the fetch has room for
            // one page only: the read stops before the end.
            emptied.store(empty_prefix, std::sync::atomic::Ordering::SeqCst);
            library
                .backdate_discover_store_call_for_test(
                    &key,
                    Utc::now() - chrono::Duration::hours(25),
                )
                .await;
            let mut registry = SourceRegistry::new();
            registry.register(std::sync::Arc::new(store(true)));
            let one_page = RecommendOptions {
                storefront_max_remote_calls: 1,
                ..RecommendOptions::default()
            };
            fetch_subject_candidates(&library, &registry, &subject, &one_page)
                .await
                .unwrap();
            let kept = library
                .get_discover_store_call(&key, chrono::Duration::hours(48))
                .await
                .unwrap();
            assert_eq!(kept.map(|hits| hits.len()), Some(9), "{empty_prefix}");
            assert!(
                library
                    .get_discover_store_call(&key, chrono::Duration::hours(24))
                    .await
                    .unwrap()
                    .is_none(),
                "an unfinished read stores no fresh answer ({empty_prefix})"
            );
        }
    }

    #[tokio::test]
    async fn a_feed_whose_later_page_fails_leaves_the_fetch_incomplete() {
        let (library, _alice) = two_member_library().await;
        let read = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let store = FeedStore {
            listed: std::sync::Arc::default(),
            read: read.clone(),
            endless: true,
            no_feeds: false,
            emptied: std::sync::Arc::default(),
            fail_later_pages: true,
            refresh_hours: None,
            second_feed: false,
        };
        let genres = vec!["Mystery".to_string()];
        let plan = FetchPlan {
            seeds: &[],
            taste_genres: &[],
            starter_genres: &genres,
            region: "us",
            budget: 6,
            allowance: None,
            exclude_series_sets: false,
            followed: None,
        };
        let fetched = fetch_one_store(&library, &store, &plan).await;
        // The second page was asked for and failed.
        assert_eq!(read.load(std::sync::atomic::Ordering::SeqCst), 2);
        // The genre search answered, but the failed feed keeps the fetch
        // incomplete, so the feed's saved candidates are not replaced.
        assert!(fetched.answered);
        assert!(!fetched.complete);
        let titles: Vec<&str> = fetched
            .candidates
            .iter()
            .map(|p| p.candidate.title.as_str())
            .collect();
        assert_eq!(titles, ["Found by genre"]);
    }
    #[tokio::test]
    async fn a_weekly_feed_answer_outlives_the_daily_prune() {
        let (library, alice) = two_member_library().await;
        let subject = DiscoverSubject::User(alice.user_id.unwrap());
        let read = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let mut registry = SourceRegistry::new();
        registry.register(std::sync::Arc::new(FeedStore {
            listed: std::sync::Arc::default(),
            read: read.clone(),
            endless: false,
            no_feeds: false,
            emptied: std::sync::Arc::default(),
            fail_later_pages: false,
            refresh_hours: Some(168),
            second_feed: false,
        }));
        let opts = RecommendOptions::default();
        fetch_subject_candidates(&library, &registry, &subject, &opts)
            .await
            .unwrap();
        assert_eq!(read.load(std::sync::atomic::Ordering::SeqCst), 1);
        // The daily prune a day and a bit later, as the discover job runs
        // it: the weekly feed's answer is still in its interval and stays.
        let later = Utc::now() + chrono::Duration::hours(25);
        library
            .prune_discover_store_calls(later - STORE_CALL_MAX_AGE, later - FEED_CALL_MAX_AGE)
            .await
            .unwrap();
        let feeds = library.store_feeds(&opts.region).await.unwrap();
        let week = chrono::Duration::hours(168);
        let kept = library
            .get_discover_store_call(&feeds[0].call_key, week)
            .await
            .unwrap();
        assert_eq!(kept.map(|hits| hits.len()), Some(9));
        // Past the longest interval honoured, it goes too.
        let much_later = Utc::now() + FEED_CALL_MAX_AGE + chrono::Duration::hours(1);
        library
            .prune_discover_store_calls(
                much_later - STORE_CALL_MAX_AGE,
                much_later - FEED_CALL_MAX_AGE,
            )
            .await
            .unwrap();
        let gone = library
            .get_discover_store_call(&feeds[0].call_key, FEED_CALL_MAX_AGE)
            .await
            .unwrap();
        assert!(gone.is_none());
    }

    #[test]
    fn the_feed_cache_is_kept_for_the_longest_interval_and_its_grace() {
        assert_eq!(
            FEED_CALL_MAX_AGE,
            chrono::Duration::hours(i64::from(FEED_MAX_REFRESH_HOURS)) + FEED_SHELF_GRACE
        );
    }
    #[tokio::test]
    async fn a_feed_the_budget_leaves_unread_leaves_the_fetch_incomplete() {
        let (library, _alice) = two_member_library().await;
        let store = FeedStore {
            listed: std::sync::Arc::default(),
            read: std::sync::Arc::default(),
            endless: false,
            no_feeds: false,
            emptied: std::sync::Arc::default(),
            fail_later_pages: false,
            refresh_hours: None,
            second_feed: true,
        };
        let plan = |budget| FetchPlan {
            seeds: &[],
            taste_genres: &[],
            starter_genres: &[],
            region: "us",
            budget,
            allowance: None,
            exclude_series_sets: false,
            followed: None,
        };
        let first = fetch_one_store(&library, &store, &plan(6)).await;
        assert!(first.answered && first.complete);
        // A day later both answers are gone; the list of feeds is not.
        let later = Utc::now() + chrono::Duration::hours(1);
        library
            .prune_discover_store_calls(later, later)
            .await
            .unwrap();
        // One call reads `top`; `next` is left unread.
        let fetched = fetch_one_store(&library, &store, &plan(1)).await;
        assert!(fetched.answered);
        assert!(!fetched.complete);
    }
    #[tokio::test]
    async fn a_weekly_feed_is_not_read_again_after_a_day_and_a_prune() {
        let (library, _alice) = two_member_library().await;
        let read = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let store = FeedStore {
            listed: std::sync::Arc::default(),
            read: read.clone(),
            endless: false,
            no_feeds: false,
            emptied: std::sync::Arc::default(),
            fail_later_pages: false,
            refresh_hours: Some(168),
            second_feed: false,
        };
        let plan = FetchPlan {
            seeds: &[],
            taste_genres: &[],
            starter_genres: &[],
            region: "us",
            budget: 6,
            allowance: None,
            exclude_series_sets: false,
            followed: None,
        };
        let first = fetch_one_store(&library, &store, &plan).await;
        assert_eq!(first.candidates.len(), 9);
        assert_eq!(read.load(std::sync::atomic::Ordering::SeqCst), 1);
        // The answer is a day and an hour old, and the discover job's prune
        // runs.
        let feeds = library.store_feeds("us").await.unwrap();
        let now = Utc::now();
        library
            .backdate_discover_store_call_for_test(
                &feeds[0].call_key,
                now - chrono::Duration::hours(25),
            )
            .await;
        library
            .prune_discover_store_calls(now - STORE_CALL_MAX_AGE, now - FEED_CALL_MAX_AGE)
            .await
            .unwrap();
        // The next fetch reuses the weekly answer: no `readFeed`.
        let again = fetch_one_store(&library, &store, &plan).await;
        assert_eq!(read.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(again.candidates.len(), 9);
    }
}
