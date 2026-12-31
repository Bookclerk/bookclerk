//! Discovery: works graph, embeddings, recommendations, purchase hints, and requests.
//!
//! # Audience
//!
//! Host binaries (`bookclerkd`, CLI) that build Discover shelves, catalog search,
//! and wishlist ranking. Storefront plugins are not expected to depend on this
//! crate directly.
//!
//! See `docs/` Discover / library product docs for operator-facing behavior.

// Pre-existing sites, grandfathered until fixed: https://github.com/Bookclerk/bookclerk/issues/284
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::expect_used
)]

mod availability;
mod candidates;
mod catalog_fill;
mod catalog_search;
mod dramatised;
mod edition_lookups;
mod edition_match;
mod embed;
mod enrich_attempts;
mod entity_pages;
/// Discover crate error types for shelves, embeddings, and catalog search.
mod error;
mod genre_concepts;
mod hide_prices;
mod identity;
mod known_for;
mod library_copy;
mod linked;
mod listening;
mod match_percent;
mod metadata_enrich;
mod passages;
mod people;
mod pool;
mod precompute;
mod price_drops;
mod price_history;
mod price_watch;
mod purchase;
mod recommend;
mod request_queue;
mod scope_filter;
mod shelf_request;
mod shelves;
mod stored_feed;
mod stored_prices;
mod stored_taste;
mod taste_alike;
mod taste_axes;
#[cfg(test)]
mod taste_eval;
mod taste_interests;
mod taste_profile;
mod title_meta;
mod title_ratings;
mod ttl_cache;
mod wish_pool;

pub use availability::{
    join_branch_availability, join_search_branch_availability, BranchAvailability,
};
pub use bookclerk_source::{
    default_preferred_language, language_rank, normalize_language, CatalogSearchField,
    CatalogSearchSort, CatalogSortDir,
};
pub use candidates::{
    gather_storefront_candidates, select_taste_seeds, CandidateFetchOptions, SeedTitle,
    StorefrontCandidate,
};
pub use catalog_fill::{
    fill_target, FillEnd, FillReport, FILL_PAGE_SIZE, MAX_FILL_PAGES, RELATED_LIMIT,
    RELATED_MAX_AGE,
};
pub use catalog_search::{
    catalog_search, catalog_search_page, catalog_search_page_from, catalog_search_start,
    catalog_search_with_field, CatalogSearchFilters, CatalogSearchHit, CatalogSearchPage,
    CatalogSearchPageOpts,
};
pub use edition_lookups::{isbn13, look_up_due_editions, LookupBatch};
pub use edition_match::{
    match_editions, EditionMatchOptions, EditionMatchScope, EditionMatchTurn, MatchedEdition,
    AUDIBLE_RETRY_AFTER,
};
pub use embed::{
    bytes_to_vector, cosine, embed_dirty_works, embed_dirty_works_from, embed_text,
    fill_from_listings, is_stand_in, open_embedder, prune_vectors, serving_of, serving_space,
    stand_in_space, text_for_wished_work, text_for_work, text_hash, text_vectors, vector_to_bytes,
    EmbedFields, EmbedPass, Embedder, HashEmbedder, KindPlan, SharedEmbedder, VectorSource,
    WishText, EMBED_PAGE_WORKS, EMBED_TEXT_FORMAT, LOCAL_HASH_DIMENSIONS, MODEL_LOCAL_HASH_V1,
    NARRATIVE_WEIGHT, OLD_SPACE_MAX_AGE, TEXT_VECTOR_MAX_AGE,
};
pub use entity_pages::{
    catalog_hit_card, listing_cards, missing_price, recording_card, store_product_card, work_cards,
    MissingPrice, StoreProduct,
};
pub use error::DiscoverError;
pub use genre_concepts::{genre_concepts_json, genre_concepts_of_text, GenreConcept, GenreFacet};
pub use identity::{
    candidate_map_key, hard_work_key, identities_match, merge_candidate_metadata,
    merge_recommendation, parse_series_index, push_edition, push_shelf_category,
    recommendation_map_key, soft_work_key, work_map_key, works_match, StoreEdition, WorkIdentity,
};
pub use known_for::{known_for, KnownFor, KnownLabel, LabelledBook};
pub use library_copy::{join_search_library_copies, LibraryCopy};
pub use linked::{linked_feed_for, LinkedFeed};
pub use match_percent::match_percent;
pub use metadata_enrich::{
    enrich_books_from_metadata, MetadataEnrichOptions, DEFAULT_MAX_REQUESTS_PER_RUN,
    METADATA_ENRICH_SOURCE_PREFIX,
};
pub use passages::{look_up_due_passages, passage_languages, PassageBatch, PASSAGE_BATCH_WORKS};
pub use people::{look_up_due_people, PersonBatch, PERSON_BATCH};
pub use pool::catalog_listing;
pub use precompute::{
    drop_hidden_seed_shelves, feed_standing, fetch_allocated_subject_candidates,
    fetch_subject_candidates, household_blend_weight, load_subject_taste, rank_subject_feed,
    refresh_subject_taste, store_key, stored_subject_feed, stored_subject_feed_state,
    subject_languages, FeedStanding, FeedWindow, FetchReport, OwnedIdentities, RankReport,
    StoredSubjectFeed, SubjectTaste, FEED_CALL_MAX_AGE, HOUSEHOLD_BLEND_WEIGHT,
    OWN_TASTE_THRESHOLD, RANKING_POLICY_VERSION, STARTER_GENRES, STARTER_GENRE_MIN_SEEDS,
    STORE_CALL_MAX_AGE, STORE_CALL_TIMEOUT, STORE_FETCH_DEADLINE,
};
pub use price_drops::{
    price_drops, CardDrop, CardPrices, DropReason, PriceDrop, PricedCard, PricedProduct,
};
pub use price_history::{price_history, PriceHistory, PricePeriod, StorePriceHistory};
pub use price_watch::{
    due_cards, watch_prices, WatchCard, WatchReport, RECOMMENDATION_EVERY, WATCH_DAILY_BUDGET,
    WISH_EVERY,
};
pub use purchase::{
    best_purchase_hint, best_purchase_hint_preferring, format_money_label,
    parse_money_label_to_cents, purchase_hints_for, resolve_purchase_hints,
    resolve_purchase_hints_batch, retain_card_recording, retain_card_recordings,
    seed_purchase_hint, PurchaseHint, PurchaseHintsQuery, PurchaseHintsResponse, StoreWait,
    WatchedWork, BATCH_DEADLINE, BREAKER_OPEN_FOR, BREAKER_TRIP_TIMEOUTS, FIRST_PRICES_WAIT,
    RATE_LIMIT_FIRST_PAUSE, RATE_LIMIT_MAX_PAUSE,
};
pub use recommend::{
    combine_wishlist_score, listening_engagement, rank_request_queue_taste, recommend,
    recommend_feed, RankedQueueEntry, RecommendOptions, Recommendation, ShelfLanguages,
    WISH_COUNT_WEIGHT,
};
pub use request_queue::{
    read_queue_entry, read_request_queue, StoredRequestQueue, REQUEST_QUEUE_MAX_AGE,
};
pub use shelf_request::{
    parse_shelf_page_request, ShelfId, ShelfPageRequest, ShelfRequestError, SHELF_ID_MAX_BYTES,
    SHELF_OFFSET_MAX, SHELF_PAGE_DEFAULT, SHELF_PAGE_MAX,
};
pub use shelves::{
    build_discover_feed, build_discover_feed_with, flatten_feed, hidden_shelves, order_shelf,
    reopen_first_screens, shelf_is_disabled, shelf_kind_catalog, store_display_name, DiscoverFeed,
    DiscoverShelf, FeedState, ShelfKindInfo, ShelfLayout, ShelfSort, ShelfTaste, FIRST_SCREEN,
    MIN_ROW_ITEMS, ROW_LEN, SERIES_CAP, SHELF_DEPTH,
};
pub use stored_feed::{ScoringContext, STORED_FEED_FORMAT};
pub use taste_alike::taste_alike;
pub use taste_axes::{
    axis_centroid, cluster, genre_paths, genre_rungs, name_axes, narrowest_genres, taste_fit,
    AxisBook, AxisScale, AxisSeed, GenreRung, AXIS_MIN_WORKS, MAX_AXIS_SEEDS, MAX_TASTE_AXES,
    MIN_TASTE_AXES, RADAR_MIN_AXES, WISH_SEED_WEIGHT,
};
pub use taste_interests::{broad_split, interests, MAX_FINE_INTERESTS};
pub use taste_profile::{
    stored_profile, vector_stamp, AxisCalibration, AxisDraft, AxisFit, BookFit, Evidence,
    FitUnavailable, ProfileAxis, ProfileGroup, ProfileMember, ProfileSeed, ProfileSpace, Reference,
    RowInterest, SeedCoverage, SemanticProfile, Spread, StoredProfile, CALIBRATION_VERSION,
    IMPORTANCE_LEAST, IMPORTANCE_MOST, MAX_PROFILE_SEEDS, SEMANTIC_PROFILE_FORMAT,
};
pub use title_meta::{
    check_title_meta_query, plan_found_cover, plan_title_meta_fill, resolve_title_meta,
    resolve_title_meta_answer, resolve_title_meta_batch, resolve_title_reviews,
    resolve_title_sample, title_meta_products, FillLookup, FillStoreLookups, FoundCoverPlan,
    Settlement, TitleMeta, TitleMetaAnswer, TitleMetaQuery, TitleMetaQueryProblem, TitleReview,
    TitleReviewsPage, TitleReviewsQuery, TITLE_META_BATCH_DEADLINE, TITLE_META_MAX_STORE_EDITIONS,
    TITLE_META_RETRY_TTL,
};
pub use title_ratings::{plan_title_ratings, resolve_title_ratings, SourceRating, TitleRatings};
pub use wish_pool::{
    pool_wish_editions, record_wish_member_offers, PooledEdition, MAX_WISH_EDITIONS,
};
