//! The Discover ranking options built from the live `[discovery]`
//! config, shared by the Discover jobs and the request-queue ranking job.

/// Builds the ranking options the jobs use from the live `[discovery]` config.
///
/// # Arguments
///
/// * `cfg` - Live configuration.
/// * `vectors` - The vectors compared for similarity, or `None` to score
///   candidates without it.
#[doc(hidden)]
pub fn discover_options(
    cfg: &bookclerk_config::Config,
    vectors: Option<bookclerk_discover::VectorSource>,
) -> bookclerk_discover::RecommendOptions {
    let similarity = vectors.is_some();
    bookclerk_discover::RecommendOptions {
        limit: cfg.discovery.recommend_limit.max(36),
        vectors: vectors.unwrap_or_else(bookclerk_discover::VectorSource::stand_in),
        region: String::from("us"),
        include_purchase_hints: false,
        external_user_id: None,
        include_listening: true,
        listening_providers: Vec::new(),
        fetch_storefront_candidates: cfg.discovery.storefront_candidates,
        storefront_seed_limit: cfg.discovery.storefront_seed_limit,
        storefront_max_remote_calls: cfg.discovery.storefront_max_remote_calls,
        exclude_graphicaudio_series_sets: cfg.discovery.exclude_graphicaudio_series_sets,
        disabled_shelves: Vec::new(),
        discover_language: None,
        embeddings_enabled: similarity,
    }
}
