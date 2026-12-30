//! External Audible source plugin for Bookclerk.

#![allow(clippy::missing_docs_in_private_items)]

use async_trait::async_trait;
use bookclerk_plugin_sdk::{manifest_capabilities, manifest_media};
use bookclerk_plugin_sdk::{
    serve, Bindings, Brand, CatalogCapabilities, CatalogDetailParams, CatalogHit,
    ContentSource as ContentSourceRole, CustomerReviews, EntityListing, Entrypoints,
    ExpandCandidatesParams, FetchTitleParams, HealthOk, Invocation, ListContributorParams,
    ListDealsParams, ListReviewsParams, ListSeriesParams, ListWantedTitlesParams,
    LoginCompleteParams, LoginParams, LoginResult, LoginStartResult, PlainFetch, PluginDescribe,
    PluginError, PluginWorker, PortalAuthMode, PurchaseHint, PurchaseHintParams,
    PurchaseHintResult, PurchaseHintsParams, QualityOffersParams, QualityOffersResult,
    ReadPersonalStateParams, ReadPersonalStateResult, RefreshCredentialsParams,
    RefreshCredentialsResult, RevokeAccountParams, ScalarLimits, ScanPage, ScanParams,
    SearchCatalogParams, SignInRequest, SignInResponse, WantedTitles, WritePersonalStateParams,
    WritePersonalStateResult, FEATURE_SCALAR_LIMITS, PRODUCT_API_VERSION,
};
use bookclerk_plugin_source_audible::catalog;
use bookclerk_plugin_source_audible::{DeviceService, DownloadOptions, OwnDevice, ServiceAddress};
use bookclerk_storefront::abi::{credentials_from_bytes, expand_seed_from_params};
use bookclerk_storefront::{CatalogSearchOpts, PurchaseHintOpts};
use serde_json::Value;

/// Audible source guest; the host serves its OAuth sign-in pages (`loginRequest`).
struct AudibleRoot;

#[async_trait(?Send)]
impl PluginWorker for AudibleRoot {
    async fn describe(&self) -> Result<PluginDescribe, PluginError> {
        Ok(PluginDescribe {
            api_version: PRODUCT_API_VERSION,
            id: "audible".into(),
            display_name: Some("Audible".into()),
            rpc_features: vec![FEATURE_SCALAR_LIMITS.into()],
            scalar_limits: ScalarLimits::default().into(),
            capabilities: manifest_capabilities(include_str!("../plugin.toml"))?,
            media: manifest_media(include_str!("../plugin.toml"))?,
            portal_auth_mode: PortalAuthMode::Oauth,
            sort_key: 0,
            brand: Some(Brand {
                id: "audible".into(),
                name: "Audible".into(),
                bg: "#F8991D".into(),
                fg: "#111111".into(),
                accent: "#D97706".into(),
                icon_url: Some(
                    "https://www.google.com/s2/favicons?domain=audible.com&sz=128".into(),
                ),
            }),
            // Audible's catalog details take an ASIN (its product id), not
            // an ISBN; its search hits carry `rank_hint` instead. A price
            // lookup by ASIN prices exactly that product, with no search.
            // Quality offers come from the content metadata endpoint, which
            // licenses nothing.
            catalog: CatalogCapabilities {
                detail_by_isbn: false,
                // Audible sells by ASIN, so it can name the ASIN of a book
                // another store sold, and rate one the library knows by it.
                detail_by_asin: true,
                customer_reviews: true,
                price_by_isbn: false,
                price_by_asin: true,
                detail_by_product_id: true,
                quality_offers: true,
                series_listing: true,
                contributor_listing: true,
                // A bare ASIN seed asks only for the similar titles.
                related_listing: true,
                // The library record and the annotations each have an
                // endpoint of their own, so neither needs the audio.
                store_records: true,
                // No feeds yet; a store bestseller feed is a later change.
                feeds: false,
                // Personal state: the position, finished mark, ratings and
                // review, and which titles are on the wishlist.
                personal_reads: bookclerk_plugin_source_audible::personal_reads(),
                personal_writes: bookclerk_plugin_source_audible::personal_writes(),
                // Whole stars, with performance and story rated apart.
                rating_scale: bookclerk_plugin_source_audible::rating_scale(),
                wanted_titles: true,
                ..CatalogCapabilities::default()
            },
            ..PluginDescribe::default()
        })
    }

    async fn open(
        &self,
        _invocation: Invocation,
        bindings: Bindings,
    ) -> Result<Entrypoints, PluginError> {
        let secrets = bindings.secrets.json_value().unwrap_or(Value::Null);
        Ok(Entrypoints {
            storefront: Some(Box::new(AudibleContentSource {
                own_device: OwnDevice::from_secrets(&secrets),
                service_address: ServiceAddress::from_secrets(&secrets),
            })),
            ..Entrypoints::default()
        })
    }
}

/// The storefront of one plugin instance.
struct AudibleContentSource {
    /// The operator's own Widevine device file, from the instance's sealed
    /// settings.
    own_device: Option<OwnDevice>,
    /// Address of the device file service the operator chose instead of
    /// AudibleCdm, from the instance's sealed settings.
    service_address: Option<ServiceAddress>,
}

fn internal(err: impl std::fmt::Display) -> PluginError {
    PluginError::internal(err.to_string())
}

/// The plugin error for a failed `fetchTitle`: `rateLimited` (with no
/// retry time, so the host applies the declared `cooldown_seconds`) when
/// Audible is throttling the account, `forbidden` with its reason when the
/// owner must allow the Widevine device service first, otherwise internal.
fn fetch_error(err: bookclerk_plugin_source_audible::AudibleError) -> PluginError {
    if err.is_throttled() {
        PluginError::rate_limited(err.to_string(), None)
    } else if err.is_refresh_kept_elsewhere() {
        PluginError::refresh_kept_elsewhere(err.to_string())
    } else if let bookclerk_plugin_source_audible::AudibleError::DeviceServiceNotAllowed(needed) =
        &err
    {
        PluginError::account_permission_needed(err.to_string(), needed)
    } else {
        internal(err)
    }
}

fn hits(hits: Vec<bookclerk_storefront::CatalogHit>) -> Vec<CatalogHit> {
    hits.into_iter().map(Into::into).collect()
}

#[async_trait(?Send)]
impl ContentSourceRole for AudibleContentSource {
    async fn health(&self) -> Result<HealthOk, PluginError> {
        Ok(HealthOk {
            ok: true,
            detail: "audible source plugin ready".into(),
        })
    }

    async fn diagnose(&self) -> Result<Vec<String>, PluginError> {
        Ok(vec!["audible plugin diagnose: ok".into()])
    }

    async fn login_start(&self, params: LoginParams) -> Result<LoginStartResult, PluginError> {
        let (session_id, url) = bookclerk_plugin_source_audible::guest_login_start(&params)
            .await
            .map_err(internal)?;
        Ok(LoginStartResult { session_id, url })
    }

    async fn login_complete(
        &self,
        params: LoginCompleteParams,
    ) -> Result<LoginResult, PluginError> {
        bookclerk_plugin_source_audible::guest_login_complete(&params.session_id)
            .await
            .map_err(internal)
    }

    async fn login_request(&self, params: SignInRequest) -> Result<SignInResponse, PluginError> {
        bookclerk_plugin_source_audible::guest_login_request(params).await
    }

    async fn scan(&self, params: ScanParams) -> Result<ScanPage, PluginError> {
        bookclerk_plugin_source_audible::guest_scan_page(&params).await
    }

    async fn fetch_title(&self, params: FetchTitleParams) -> Result<PlainFetch, PluginError> {
        let scratch = bookclerk_plugin_sdk::FetchScratch::open(&params).map_err(internal)?;
        let creds = params
            .credentials
            .as_deref()
            .ok_or_else(|| PluginError::invalid_params("fetchTitle requires host credentials"))?;
        let creds = credentials_from_bytes(creds)
            .map_err(|e| PluginError::invalid_params(e.to_string()))?;
        let source_config = params.source_config.json_value().unwrap_or(Value::Null);
        let options = DownloadOptions {
            own_device: self.own_device.clone(),
            device_service: DeviceService::choose(
                &source_config,
                self.service_address.as_ref(),
                &params.account_permissions,
            ),
            ..DownloadOptions::from_host(&params.fetch, &source_config)
        };
        bookclerk_plugin_source_audible::guest_fetch_title(
            &creds,
            &params.title_id,
            &scratch,
            &options,
            params.fetch.records_only,
            params.refresh_kept_elsewhere,
        )
        .await
        .map_err(fetch_error)
    }

    async fn read_personal_state(
        &self,
        params: ReadPersonalStateParams,
    ) -> Result<ReadPersonalStateResult, PluginError> {
        bookclerk_plugin_source_audible::guest_read_personal_state(&params).await
    }

    async fn write_personal_state(
        &self,
        params: WritePersonalStateParams,
    ) -> Result<WritePersonalStateResult, PluginError> {
        bookclerk_plugin_source_audible::guest_write_personal_state(&params).await
    }

    async fn list_wanted_titles(
        &self,
        params: ListWantedTitlesParams,
    ) -> Result<WantedTitles, PluginError> {
        bookclerk_plugin_source_audible::guest_list_wanted_titles(&params).await
    }

    async fn quality_offers(
        &self,
        params: QualityOffersParams,
    ) -> Result<QualityOffersResult, PluginError> {
        let creds = params.credentials.as_deref().ok_or_else(|| {
            PluginError::invalid_params("qualityOffers requires host credentials")
        })?;
        let creds = credentials_from_bytes(creds)
            .map_err(|e| PluginError::invalid_params(e.to_string()))?;
        bookclerk_plugin_source_audible::guest_quality_offers(&creds, &params)
            .await
            .map_err(fetch_error)
    }

    async fn refresh_credentials(
        &self,
        params: RefreshCredentialsParams,
    ) -> Result<RefreshCredentialsResult, PluginError> {
        let creds = credentials_from_bytes(&params.credentials)
            .map_err(|e| PluginError::invalid_params(e.to_string()))?;
        bookclerk_plugin_source_audible::guest_refresh_credentials(&creds, params.refresh_within_ms)
            .await
            .map_err(|err| match err {
                bookclerk_plugin_source_audible::AudibleError::Auth(_) => PluginError::new(
                    bookclerk_plugin_sdk::PluginErrorCode::Unauthorized,
                    err.to_string(),
                ),
                other => internal(other),
            })
    }

    async fn revoke_account(&self, params: RevokeAccountParams) -> Result<(), PluginError> {
        let Some(creds) = params.credentials.as_deref() else {
            return Ok(());
        };
        let creds = credentials_from_bytes(creds)
            .map_err(|e| PluginError::invalid_params(e.to_string()))?;
        let device = bookclerk_plugin_source_audible::guest_revoke_account(&creds)
            .await
            .map_err(internal)?;
        tracing::info!(
            account = %params.account_id,
            device = device.as_deref().unwrap_or("unknown"),
            "deregistered Audible device"
        );
        Ok(())
    }

    async fn search_catalog(
        &self,
        params: SearchCatalogParams,
    ) -> Result<Vec<CatalogHit>, PluginError> {
        catalog::search_catalog(&CatalogSearchOpts::from(params))
            .await
            .map(hits)
            .map_err(PluginError::from)
    }

    /// The public catalog record for an ASIN, with its ratings and audio
    /// sample: in the marketplace asked for, or in the first that lists a
    /// product id nobody named one for.
    async fn catalog_detail(
        &self,
        params: CatalogDetailParams,
    ) -> Result<Option<CatalogHit>, PluginError> {
        let asin = params.asin.as_deref().unwrap_or(&params.product_id);
        catalog::catalog_detail(asin, params.region.as_deref())
            .await
            .map(|hit| hit.map(Into::into))
            .map_err(PluginError::from)
    }

    /// What Audible's customers wrote about a book.
    async fn list_reviews(
        &self,
        params: ListReviewsParams,
    ) -> Result<CustomerReviews, PluginError> {
        catalog::list_reviews(&params)
            .await
            .map_err(PluginError::from)
    }

    async fn expand_candidates(
        &self,
        params: ExpandCandidatesParams,
    ) -> Result<Vec<CatalogHit>, PluginError> {
        let (seed, limit) = expand_seed_from_params(params);
        catalog::expand_candidates(&seed, limit)
            .await
            .map(hits)
            .map_err(internal)
    }

    async fn purchase_hint(
        &self,
        params: PurchaseHintParams,
    ) -> Result<Option<PurchaseHint>, PluginError> {
        catalog::purchase_hint(&PurchaseHintOpts::from(params))
            .await
            .map(|hint| hint.map(Into::into))
            .map_err(PluginError::from)
    }

    /// An exact ASIN lookup prices that product; a title search answers
    /// every listing it found as a priced record.
    async fn purchase_hint_result(
        &self,
        params: PurchaseHintParams,
    ) -> Result<PurchaseHintResult, PluginError> {
        catalog::purchase_answer(&PurchaseHintOpts::from(params))
            .await
            .map(PurchaseHintResult::from)
            .map_err(PluginError::from)
    }

    /// One catalog request prices up to fifty products, so a page of cards
    /// and their title-search records is one or two calls.
    async fn purchase_hints_results(
        &self,
        params: PurchaseHintsParams,
    ) -> Result<Vec<PurchaseHintResult>, PluginError> {
        let opts: Vec<PurchaseHintOpts> = params
            .queries
            .into_iter()
            .map(PurchaseHintOpts::from)
            .collect();
        catalog::purchase_answers(&opts)
            .await
            .map(|answers| answers.into_iter().map(PurchaseHintResult::from).collect())
            .map_err(PluginError::from)
    }

    /// A series ASIN lists its books in series order, a page of product
    /// lookups at a time.
    async fn list_series(&self, params: ListSeriesParams) -> Result<EntityListing, PluginError> {
        catalog::list_series(
            &params.store_series_id,
            &params.region,
            params.page,
            params.limit,
        )
        .await
        .map(EntityListing::from)
        .map_err(PluginError::from)
    }

    /// An author ASIN lists the books a name search finds that credit that
    /// ASIN; Audible has no author endpoint, and narrators carry no ASIN.
    async fn list_contributor(
        &self,
        params: ListContributorParams,
    ) -> Result<EntityListing, PluginError> {
        catalog::list_author(
            &params.store_contributor_id,
            params.name.as_deref(),
            &params.region,
            params.page,
            params.limit,
        )
        .await
        .map(EntityListing::from)
        .map_err(PluginError::from)
    }

    /// Audible has no deals feed; answer an empty list rather than
    /// "unsupported" so Discover treats it like any store without deals.
    async fn list_deals(&self, _params: ListDealsParams) -> Result<Vec<CatalogHit>, PluginError> {
        Ok(Vec::new())
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    serve(AudibleRoot).await?;
    Ok(())
}
