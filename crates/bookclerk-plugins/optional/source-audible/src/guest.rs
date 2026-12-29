//! Guest-process helpers for the external Audible source plugin.
//!
//! Credentials are opaque JSON (`authfile_b64`, optional `widevine_b64`). The
//! host seals them; this module never opens the library DB.
//!
//! Note: native HTTP uses `bookclerk_plugin_sdk::http` (CONNECT through the
//! workerd socket proxy). Nested jail is `NetPolicy::Deny`. The browser
//! sign-in binds no listener: the host serves it on the library's own origin
//! (`LoginParams.sign_in`) and hands each request to [`guest_login_request`].

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use crate::drm::{
    decrypt_adrm, decrypt_cenc, join_cache_component, validated_fs_path, CencDecryptRequest,
    DecryptRequest,
};
use audible_rs::api::client::Client;
use audible_rs::auth::login::{self as login_flow, LoginForm, LoginHandler, LoginServer};
use audible_rs::auth::Authenticator;
use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use bookclerk_mp4::{
    brand_durations_from_chapter_info, brand_trim_range, parse_mp4,
    rebase_chapters_after_brand_trim, remux_progressive_in_place,
    runtime_length_ms_from_chapter_info, track_duration_ms, BrandDurations, CopySamples,
    RemuxOptions, TrimRange,
};
use bookclerk_plugin_sdk::{
    scan_page, FetchScratch, FetchedFileRole, FetchedStream, LoginParams, LoginResult,
    OriginHeader, PlainFetch, PluginError, ScanPage, ScanParams, SignInField, SignInFieldKind,
    SignInFieldOption, SignInForm, SignInRequest, SignInResponse, SourceAccount, StorePage,
    MAX_SCAN_CURSOR_BYTES, MAX_SIGN_IN_FORM_TEXT_BYTES,
};
use bookclerk_storefront::abi::{credentials_to_bytes, scan_credential};
use serde_json::{json, Value};
use tokio::task::JoinHandle;
use uuid::Uuid;

use crate::artifacts::{
    companion_pdf, download_cover_jpeg, fetch_chapter_info, save_annotations, save_catalog_record,
};
use crate::auth::{export_authfile_plain_bytes, login_defaults, session_from_authenticator};
use crate::cdm::{AccountCdm, Wvd, WIDEVINE_FIELD};
use crate::download::{fetch_and_download_with_client, AccountClient, DrmKind};
use crate::error::{AudibleError, Result};
use crate::options::DownloadOptions;
use crate::sync::{fetch_library_page, LibraryPageRequest, LibraryPageRows};
use crate::ID;

/// In-flight LoginServer OAuth waiting for [`guest_login_complete`].
struct PendingGuestLogin {
    /// Operator-facing account label to persist after OAuth completes.
    label: Option<String>,
    /// Background task that finishes LoginServer and registers the device.
    handle: JoinHandle<Result<Authenticator>>,
}

/// Process-wide map of `session_id` → in-flight guest OAuth (host never sees the authenticator).
fn pending_logins() -> &'static Mutex<HashMap<String, PendingGuestLogin>> {
    static PENDING: OnceLock<Mutex<HashMap<String, PendingGuestLogin>>> = OnceLock::new();
    PENDING.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Process-wide map of `session_id` → the handler answering that sign-in's
/// browser requests, until [`guest_login_complete`] collects it.
fn sign_in_handlers() -> &'static Mutex<HashMap<String, LoginHandler>> {
    static HANDLERS: OnceLock<Mutex<HashMap<String, LoginHandler>>> = OnceLock::new();
    HANDLERS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Start LoginServer OAuth; return `(session_id, browser_url)`.
///
/// The host serves the sign-in under `params.sign_in.path` on the library's
/// own origin and forwards each browser request to [`guest_login_request`];
/// the URL returned is the config page under that path. Completes later via
/// [`guest_login_complete`].
///
/// # Errors
///
/// Returns [`AudibleError::Auth`] when the host offered no sign-in path or
/// the session map is poisoned.
pub async fn guest_login_start(params: &LoginParams) -> Result<(String, String)> {
    let marketplace = params.marketplace.trim().to_ascii_lowercase();
    let path = params.sign_in.path.trim();
    if path.is_empty() {
        return Err(AudibleError::Auth(
            "Audible sign-in needs the host to serve it (LoginParams.signIn); update Bookclerk"
                .into(),
        ));
    }
    let defaults = login_defaults((!marketplace.is_empty()).then_some(marketplace.as_str()));
    let timeout = Duration::from_secs(params.timeout_secs.unwrap_or(300));
    let label = params.label.clone();

    let (handler, waiter) = LoginServer::prepare_at(defaults, path).into_handler();
    // The config page answers at the bare path too; hosts trim a trailing
    // slash, so hand out the form that survives it.
    let url = handler.landing_path().trim_end_matches('/').to_owned();
    let handle = tokio::spawn(async move {
        let login = waiter.wait(timeout).await?;
        register_after_login(login).await
    });

    let session_id = Uuid::new_v4().to_string();
    sign_in_handlers()
        .lock()
        .map_err(|_| AudibleError::Auth("guest sign-in handler lock poisoned".into()))?
        .insert(session_id.clone(), handler);
    pending_logins()
        .lock()
        .map_err(|_| AudibleError::Auth("guest login session lock poisoned".into()))?
        .insert(session_id.clone(), PendingGuestLogin { label, handle });

    Ok((session_id, url))
}

/// Answers one browser request of a sign-in [`guest_login_start`] began.
///
/// # Errors
///
/// Returns `not_found` when the session is unknown or already collected,
/// and `invalid_params` when the host's request has a method, target or
/// header the HTTP types refuse.
pub async fn guest_login_request(
    request: SignInRequest,
) -> std::result::Result<SignInResponse, PluginError> {
    let handler = sign_in_handlers()
        .lock()
        .map_err(|_| PluginError::internal("guest sign-in handler lock poisoned"))?
        .get(&request.session_id)
        .cloned()
        .ok_or_else(|| PluginError::not_found("unknown or finished sign-in session"))?;
    let answer = handler
        .answer(
            &request.method,
            &request.target,
            request
                .headers
                .iter()
                .map(|header| (header.name.as_str(), header.value.as_str())),
            request.body,
        )
        .await
        .map_err(|err| PluginError::invalid_params(err.to_string()))?;
    Ok(SignInResponse {
        status: answer.status,
        headers: answer
            .headers
            .into_iter()
            .map(|(name, value)| OriginHeader { name, value })
            .collect(),
        body: answer.body,
        finished: answer.finished,
        form: answer.form.map(sign_in_form).into_iter().collect(),
    })
}

/// The form the library writes for the Audible sign-in: the store, the
/// Amazon email and password, and a way to Amazon's own page (for a passkey,
/// say).
fn sign_in_form(form: LoginForm) -> SignInForm {
    let field = |name: &str, label: &str, kind| SignInField {
        name: name.into(),
        label: label.into(),
        kind,
        value: None,
        options: Vec::new(),
    };
    let mut fields = vec![
        SignInField {
            value: Some(form.marketplace),
            options: form
                .marketplaces
                .into_iter()
                .map(|(value, label)| SignInFieldOption { value, label })
                .collect(),
            ..field("marketplace", "Audible store", SignInFieldKind::Choice)
        },
        SignInField {
            value: (!form.email.is_empty()).then(|| form_text(&form.email)),
            ..field(
                "email",
                "Amazon email or phone number",
                SignInFieldKind::Username,
            )
        },
        field("password", "Amazon password", SignInFieldKind::Password),
    ];
    if form.restart {
        fields.push(SignInField {
            value: Some("1".into()),
            ..field("restart", "", SignInFieldKind::Hidden)
        });
    }
    SignInForm {
        action: form.action,
        note: Some("Choose the Audible store you buy from and sign in with Amazon.".into()),
        error: form.error.as_deref().map(form_text),
        fields,
        submit_label: "Sign in".into(),
        other_label: Some("Sign in on Amazon's page instead".into()),
    }
}

/// `text` cut to what a sign-in form may show, with no control characters.
fn form_text(text: &str) -> String {
    let max = usize::try_from(MAX_SIGN_IN_FORM_TEXT_BYTES).unwrap_or(usize::MAX);
    let mut out = String::new();
    for c in text.chars().filter(|c| !c.is_control()) {
        if out.len() + c.len_utf8() > max {
            break;
        }
        out.push(c);
    }
    out
}

/// Exchanges the LoginServer authorization code for an audible-rs [`Authenticator`].
async fn register_after_login(
    login: audible_rs::auth::login::ServerLogin,
) -> Result<Authenticator> {
    let http = audible_rs::HttpClient::builder()
        .connect_timeout(Duration::from_secs(30))
        .build()
        .map_err(|err| AudibleError::Auth(err.to_string()))?;
    let auth = login_flow::register(
        &http,
        &login.locale,
        &login.device,
        &login.pkce,
        &login.code,
        login.with_username,
    )
    .await?;
    Ok(auth)
}

/// Await a pending OAuth session and return account + opaque credential bytes.
///
/// # Errors
///
/// Returns an error when the operation fails.
pub async fn guest_login_complete(session_id: &str) -> Result<LoginResult> {
    let pending = pending_logins()
        .lock()
        .map_err(|_| AudibleError::Auth("guest login session lock poisoned".into()))?
        .remove(session_id)
        .ok_or_else(|| {
            AudibleError::Auth(format!(
                "unknown or expired guest login session `{session_id}`"
            ))
        })?;

    let finished = pending.handle.await;
    // The browser pages stop answering once the sign-in is collected.
    if let Ok(mut handlers) = sign_in_handlers().lock() {
        handlers.remove(session_id);
    }
    let auth =
        finished.map_err(|e| AudibleError::Auth(format!("guest login task failed: {e}")))??;

    let session = session_from_authenticator(&auth, pending.label);
    let credentials = credentials_json_from_auth(&auth, None)?;
    let credentials =
        credentials_to_bytes(&credentials).map_err(|e| AudibleError::Auth(e.to_string()))?;

    Ok(LoginResult {
        account: SourceAccount {
            account_id: session.account_id,
            source: ID.into(),
            marketplace: session.marketplace,
            label: session.label,
            scan_enabled: true,
        },
        credentials: Some(credentials),
    })
}

/// Where an Audible scan pass stands between pages: the library listing's
/// continuation token and the delta state token the pass's first page
/// returned (Audible sends it only there, so the pass carries it to the last
/// page, which hands it to the host).
///
/// It is the plugin's own store cursor: the SDK's [`scan_page`] helper wraps
/// it in the scan cursor the host sees.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AudibleScanCursor {
    /// Continuation token of the next library page.
    #[serde(rename = "c")]
    pub continuation: String,
    /// State token the pass has seen so far, if any.
    #[serde(rename = "t", default, skip_serializing_if = "Option::is_none")]
    pub state_token: Option<String>,
}

impl AudibleScanCursor {
    /// Reads a store cursor this plugin wrote; the empty cursor starts a pass.
    ///
    /// # Errors
    ///
    /// Returns an `invalid_cursor` [`PluginError`] for text this plugin did
    /// not write.
    pub fn parse(cursor: &str) -> std::result::Result<Option<Self>, PluginError> {
        if cursor.is_empty() {
            return Ok(None);
        }
        serde_json::from_str::<Self>(cursor)
            .ok()
            .filter(|c| !c.continuation.is_empty())
            .map(Some)
            .ok_or_else(|| PluginError::invalid_cursor("not a scan cursor this plugin wrote"))
    }
}

/// RPC scan: one page of one account's pass (the host upserts books).
///
/// With a non-empty `syncToken` the pass is a delta: Audible lists items
/// added or revoked since that state token, revoked ASINs come back in
/// `removed`, and the pass ends with `complete = false`. Without one the pass
/// lists the whole active library and ends `complete`. Either way the last
/// page returns the state token Audible issued for the pass, so the next
/// pass can be a delta. The SDK's [`scan_page`] helper pages Audible's
/// library pages into scan replies.
///
/// # Arguments
///
/// * `params` - The pass's account, credential, options, cursor and sync
///   token.
///
/// # Errors
///
/// Returns `invalid_cursor` for a cursor this plugin did not write, and
/// `internal` when the credential is missing or invalid, the page request
/// fails, or the next cursor would exceed `maxScanCursorBytes`.
pub async fn guest_scan_page(params: &ScanParams) -> std::result::Result<ScanPage, PluginError> {
    let creds = scan_credential(params).map_err(|e| internal(AudibleError::Auth(e.to_string())))?;
    let (auth, refreshed) = capturing_authenticator(&creds).map_err(internal)?;
    let marketplace = auth.locale().country_code.to_string();
    let client = client_for(auth, params.credential.refresh_kept_elsewhere).map_err(internal)?;
    let (client, marketplace) = (&client, marketplace.as_str());
    let mut page = scan_library_pages(params, |request| async move {
        fetch_library_page(client, &params.account_id, marketplace, &request).await
    })
    .await?;
    page.refreshed_credentials = refreshed.hand_back(&creds);
    Ok(page)
}

/// Answers one scan call from Audible's library pages, fetched by `fetch`.
///
/// # Errors
///
/// Returns `invalid_cursor` for a cursor this plugin did not write, and
/// `internal` when `fetch` fails or the next cursor is too long.
async fn scan_library_pages<F, Fut>(
    params: &ScanParams,
    fetch: F,
) -> std::result::Result<ScanPage, PluginError>
where
    F: FnOnce(LibraryPageRequest) -> Fut,
    Fut: std::future::Future<Output = Result<LibraryPageRows>>,
{
    scan_page(params, |store_cursor, _| async move {
        let cursor = AudibleScanCursor::parse(&store_cursor)?;
        let request_token = Some(params.sync_token.clone()).filter(|t| !t.is_empty());
        let (continuation, seen) = match cursor {
            Some(c) => (Some(c.continuation), c.state_token),
            None => (None, None),
        };
        let request = LibraryPageRequest {
            continuation,
            state_token: request_token.clone(),
            page_size: params.page_size,
            import_episodes: params.import_episodes,
            import_plus_titles: params.import_plus_titles,
        };
        let rows = fetch(request).await.map_err(internal)?;
        store_page_from_rows(rows, seen, request_token).map_err(internal)
    })
    .await
}

/// A plugin error for an Audible failure, as the host reports it: an
/// expired sign-in this call may not refresh is
/// [`PluginError::refresh_kept_elsewhere`], so the host asks its keeper.
pub(crate) fn internal(err: AudibleError) -> PluginError {
    if err.is_refresh_kept_elsewhere() {
        PluginError::refresh_kept_elsewhere(err.to_string())
    } else {
        PluginError::internal(err.to_string())
    }
}

/// The Audible client for one guest call. With `refresh_kept_elsewhere`
/// (another install keeps the account's sign-in) it never renews the access
/// token, and an already expired one fails at once rather than mid-call.
///
/// # Errors
///
/// Returns [`AudibleError::RefreshKeptElsewhere`] for an expired token the
/// call may not refresh, or the client build error.
pub(crate) fn client_for(auth: Authenticator, refresh_kept_elsewhere: bool) -> Result<Client> {
    if refresh_kept_elsewhere && auth.access_token_expired() {
        return Err(AudibleError::RefreshKeptElsewhere(
            "the access token has expired".into(),
        ));
    }
    let builder = Client::builder(auth).forbid_token_refresh(refresh_kept_elsewhere);
    #[cfg(test)]
    let builder = match TEST_BASE.try_with(url::Url::clone) {
        Ok(base) => builder
            .api_base_override(base.clone())
            .auth_base_override(base),
        Err(_) => builder,
    };
    builder.build().map_err(AudibleError::from)
}

#[cfg(test)]
tokio::task_local! {
    /// Where [`client_for`] sends a test's Audible calls instead of the
    /// store, so the guest entrypoints run whole against a stand-in.
    pub(crate) static TEST_BASE: url::Url;
}

/// Turns one library page into a store page: a middle page carries the
/// continuation and the state token seen so far in its cursor; the last page
/// hands that token (or, when Audible sent none, the token the pass started
/// from) to the host and is `complete` only for a full pass.
///
/// # Errors
///
/// Returns an error when the cursor cannot be encoded.
fn store_page_from_rows(
    rows: LibraryPageRows,
    seen: Option<String>,
    request_token: Option<String>,
) -> Result<StorePage> {
    let cap = usize::try_from(MAX_SCAN_CURSOR_BYTES).unwrap_or(usize::MAX);
    let seen = seen.or(rows.state_token);
    let mut page = StorePage {
        books: rows.books,
        removed: rows.removed,
        store_pages: Some(1),
        ..StorePage::default()
    };
    match rows.next_continuation {
        Some(next) => {
            let next = AudibleScanCursor {
                continuation: next,
                state_token: seen,
            };
            page.next =
                serde_json::to_string(&next).map_err(|e| AudibleError::Sync(e.to_string()))?;
        }
        None => {
            page.sync_token = seen.or(request_token.clone()).unwrap_or_default();
            if page.sync_token.len() > cap {
                page.sync_token.clear();
            }
            page.complete = request_token.is_none();
        }
    }
    Ok(page)
}

#[cfg(test)]
mod scan_page_tests {
    use super::*;

    fn rows(next: Option<&str>, token: Option<&str>) -> LibraryPageRows {
        LibraryPageRows {
            books: Vec::new(),
            removed: vec!["B0GONE".into()],
            next_continuation: next.map(str::to_string),
            state_token: token.map(str::to_string),
        }
    }

    #[test]
    fn cursors_parse_back_and_refuse_foreign_text() {
        assert_eq!(AudibleScanCursor::parse(""), Ok(None));
        let cursor = AudibleScanCursor {
            continuation: "c1".into(),
            state_token: Some("s1".into()),
        };
        let text = serde_json::to_string(&cursor).unwrap();
        assert_eq!(AudibleScanCursor::parse(&text), Ok(Some(cursor)));
        for bad in ["page:2", "{}", r#"{"c":""}"#, "null"] {
            let err = AudibleScanCursor::parse(bad).unwrap_err();
            assert_eq!(
                err.code,
                bookclerk_plugin_sdk::PluginErrorCode::InvalidCursor
            );
        }
    }

    #[test]
    fn a_full_pass_carries_the_first_page_token_to_the_last_page() {
        let first = store_page_from_rows(rows(Some("c1"), Some("s1")), None, None).unwrap();
        assert!(!first.complete);
        assert!(first.sync_token.is_empty());
        let cursor = AudibleScanCursor::parse(&first.next).unwrap().unwrap();
        assert_eq!(cursor.state_token.as_deref(), Some("s1"));
        let last = store_page_from_rows(rows(None, None), cursor.state_token, None).unwrap();
        assert!(last.complete);
        assert!(last.next.is_empty());
        assert_eq!(last.sync_token, "s1");
        assert_eq!(last.removed, ["B0GONE"]);
    }

    #[test]
    fn a_delta_pass_is_not_complete_and_keeps_its_token_without_a_new_one() {
        let last = store_page_from_rows(rows(None, None), None, Some("old".into())).unwrap();
        assert!(!last.complete);
        assert_eq!(last.sync_token, "old");
        let fresh =
            store_page_from_rows(rows(None, Some("new")), None, Some("old".into())).unwrap();
        assert_eq!(fresh.sync_token, "new");
    }

    #[tokio::test]
    async fn a_pass_walks_audible_pages_through_the_helper() {
        let params = |cursor: &str, token: &str| ScanParams {
            cursor: cursor.into(),
            sync_token: token.into(),
            page_size: 7,
            ..ScanParams::default()
        };
        let first = scan_library_pages(&params("", ""), |request| async move {
            assert_eq!(request.continuation, None);
            assert_eq!(request.state_token, None);
            assert_eq!(request.page_size, 7);
            Ok(rows(Some("c1"), Some("s1")))
        })
        .await
        .unwrap();
        assert!(!first.complete && first.sync_token.is_empty());
        assert!(first.next_cursor.starts_with("sp1.0."));
        let last = scan_library_pages(&params(&first.next_cursor, ""), |request| async move {
            assert_eq!(request.continuation.as_deref(), Some("c1"));
            Ok(rows(None, None))
        })
        .await
        .unwrap();
        assert!(last.complete && last.next_cursor.is_empty());
        assert_eq!(last.sync_token, "s1");
        assert_eq!(last.removed, ["B0GONE"]);

        // A delta pass sends its token to Audible and is never complete.
        let delta = scan_library_pages(&params("", "old"), |request| async move {
            assert_eq!(request.state_token.as_deref(), Some("old"));
            Ok(rows(None, None))
        })
        .await
        .unwrap();
        assert!(!delta.complete);
        assert_eq!(delta.sync_token, "old");

        // A store failure is internal; a foreign cursor restarts the pass.
        let err = scan_library_pages(&params("", ""), |_| async {
            Err(AudibleError::Sync("down".into()))
        })
        .await
        .unwrap_err();
        assert_eq!(err.code, bookclerk_plugin_sdk::PluginErrorCode::Internal);
        let err = scan_library_pages(&params("page:2", ""), |_| async { Ok(rows(None, None)) })
            .await
            .unwrap_err();
        assert_eq!(
            err.code,
            bookclerk_plugin_sdk::PluginErrorCode::InvalidCursor
        );
        let err = scan_library_pages(&params("sp1.0.{}", ""), |_| async { Ok(rows(None, None)) })
            .await
            .unwrap_err();
        assert_eq!(
            err.code,
            bookclerk_plugin_sdk::PluginErrorCode::InvalidCursor
        );
    }

    #[test]
    fn oversized_tokens_never_reach_the_host() {
        let long = "x".repeat(usize::try_from(MAX_SCAN_CURSOR_BYTES).unwrap() + 1);
        let last = store_page_from_rows(rows(None, Some(&long)), None, None).unwrap();
        assert!(last.sync_token.is_empty());
    }
}

/// Deregister the Audible device that login registered for these credentials.
///
/// Only this device is removed (`deregister_all = false`); the account's other
/// devices stay. Amazon invalidates the tokens on success, so the host deletes
/// the credentials afterwards either way.
///
/// # Arguments
///
/// * `credentials` - Credential JSON exactly as login returned it.
///
/// # Returns
///
/// The device name Amazon assigned at registration, when the credentials
/// record one.
///
/// # Errors
///
/// Returns an error when the credentials do not parse, the token refresh
/// fails, or Amazon rejects the deregistration.
pub async fn guest_revoke_account(credentials: &Value) -> Result<Option<String>> {
    let auth = authenticator_from_credentials(credentials)?;
    let client = Client::new(auth).map_err(AudibleError::from)?;
    deregister_device(&client).await
}

/// Deregister the device behind `client`, leaving the account's other
/// devices registered.
///
/// Exposed for wiremock CI tests (inject a [`Client`] with
/// `auth_base_override`).
///
/// # Returns
///
/// The device name Amazon assigned at registration, when known.
///
/// # Errors
///
/// Returns an error when the token refresh fails or Amazon rejects the
/// deregistration.
pub async fn deregister_device(client: &Client) -> Result<Option<String>> {
    Ok(client.deregister(false).await?)
}

/// Answers `qualityOffers`: the stream the account would download for each
/// title today, from Audible's content metadata (nothing is licensed).
///
/// The instance's settings (`bitrate`, `widevine`, `xhe_aac`) pick the
/// request, as for a download. A
/// token refreshed on the way is handed back.
///
/// # Errors
///
/// Returns an error when the credentials do not sign in or Audible
/// throttles the account.
pub async fn guest_quality_offers(
    credentials: &Value,
    params: &bookclerk_plugin_sdk::QualityOffersParams,
) -> Result<bookclerk_plugin_sdk::QualityOffersResult> {
    let (auth, refreshed) = capturing_authenticator(credentials)?;
    let marketplace = auth.locale().country_code.to_string();
    let client = client_for(auth, params.refresh_kept_elsewhere)?;
    let source_config = params.source_config.json_value().unwrap_or(Value::Null);
    let options = DownloadOptions::from_host(&params.fetch, &source_config);
    let mut result =
        crate::quality::quality_offers_with_client(&client, &marketplace, params, &options).await?;
    result.refreshed_credentials = refreshed.hand_back(credentials);
    Ok(result)
}

/// Renews the account's access token when it expires within
/// `refresh_within_ms` (`ContentSource.refreshCredentials`), as the install
/// that keeps the sign-in does ahead of expiry, and hands back the renewed
/// credentials with the token's expiry.
///
/// # Errors
///
/// Returns an error when the credentials do not decode or Audible refuses
/// the refresh.
pub async fn guest_refresh_credentials(
    credentials: &Value,
    refresh_within_ms: u64,
) -> Result<bookclerk_plugin_sdk::RefreshCredentialsResult> {
    let (auth, refreshed) = capturing_authenticator(credentials)?;
    let client = Client::new(auth).map_err(AudibleError::from)?;
    let within = std::time::Duration::from_millis(refresh_within_ms).as_secs_f64();
    let (_, expires) = client
        .refresh_access_token_within(within)
        .await
        .map_err(refresh_error)?;
    Ok(bookclerk_plugin_sdk::RefreshCredentialsResult {
        refreshed_credentials: refreshed.hand_back(credentials),
        valid_until_unix_ms: expires
            .and_then(|secs| std::time::Duration::try_from_secs_f64(secs).ok())
            .and_then(|until| u64::try_from(until.as_millis()).ok()),
    })
}

/// Classifies a failed token refresh as a lost sign-in or a passing failure.
///
/// Only a refusal of the refresh token itself means the sign-in is gone:
/// Amazon's token endpoint answers `400` (`invalid_grant`), `401` or `403`,
/// and a missing refresh token can never refresh. Every other status (a
/// timeout, a rate limit, a 5xx) is a passing failure the keeper retries.
///
/// # Arguments
///
/// * `err` - the error the refresh returned.
///
/// # Returns
///
/// [`AudibleError::Auth`] for a refusal, otherwise the ordinary conversion.
fn refresh_error(err: audible_rs::api::client::ApiError) -> AudibleError {
    use bookclerk_plugin_sdk::http::StatusCode;
    match err {
        audible_rs::api::client::ApiError::TokenRefresh(
            StatusCode::BAD_REQUEST | StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN,
        )
        | audible_rs::api::client::ApiError::NoRefreshToken => AudibleError::Auth(err.to_string()),
        other => AudibleError::from(other),
    }
}

/// Download + decrypt one title into the guest's scratch folder; return the
/// clear files as streamed bodies (never encrypted on the wire).
///
/// `options` holds the host's fetch knobs and the instance's settings; with
/// `records_only` nothing but the store's records is fetched. Packaging
/// stays with the host.
///
/// # Errors
///
/// Returns an error when the operation fails.
pub async fn guest_fetch_title(
    credentials: &Value,
    title_id: &str,
    scratch: &FetchScratch,
    options: &DownloadOptions,
    records_only: bool,
    refresh_kept_elsewhere: bool,
) -> Result<PlainFetch> {
    let cache_dir = scratch.dir();
    let (auth, refreshed) = capturing_authenticator(credentials)?;
    let marketplace = auth.locale().country_code.to_string();
    let account_id = auth
        .customer_id()
        .map(str::to_string)
        .unwrap_or_else(|| "audible".into());
    let client = client_for(auth, refresh_kept_elsewhere)?;
    let account_client = AccountClient {
        client: std::sync::Arc::new(client),
        account_id,
        marketplace: marketplace.clone(),
    };

    let account_cdm = AccountCdm::new(credentials);
    if records_only {
        let files = only_store_records(&account_client, title_id, options, scratch).await?;
        return Ok(PlainFetch {
            files,
            refreshed_credentials: hand_back_with_cdm(&refreshed, credentials, None),
            ..PlainFetch::default()
        });
    }
    let (account, downloaded, _summary) =
        fetch_and_download_with_client(account_client, &account_cdm, title_id, options, cache_dir)
            .await?;

    let work_dir = join_cache_component(cache_dir, title_id)
        .map_err(|e| AudibleError::Other(anyhow::anyhow!("{e}")))?;
    tokio::fs::create_dir_all(&work_dir).await?;
    let (chapter_info, cover_path) =
        fetch_companions(&account, title_id, options, &work_dir).await?;

    let m4b_name = format!("{title_id}.m4b");
    let m4b_path = join_cache_component(&work_dir, &m4b_name)
        .map_err(|e| AudibleError::Other(anyhow::anyhow!("{e}")))?;

    let cut = if options.strip_brand_audio {
        brand_trim(chapter_info.as_ref(), &downloaded.path, title_id).await
    } else {
        None
    };
    let trim = cut.map(|cut| cut.range);
    // Measured before the cut: the audio left cannot tell whether it ends
    // where the window does because of the cut.
    let applied = match cut {
        Some(cut) => {
            let source_ms = match cut.brand.outro_ms {
                0 => None,
                _ => audio_length_ms(&downloaded.path).await,
            };
            Some(cut_made(cut, source_ms, title_id))
        }
        None => None,
    };
    // Whether the audio handed back lost its brand intro and outro, so the
    // chapters move with it (exactly once, here: the host never rebases a
    // store's own chapters).
    let mut trimmed = false;

    let plain_path = if downloaded.needs_decrypt {
        match downloaded.drm_kind {
            DrmKind::Adrm => {
                let key = downloaded.key.clone().ok_or_else(|| {
                    AudibleError::License(format!("{title_id}: Adrm download missing key"))
                })?;
                let iv = downloaded.iv.clone().ok_or_else(|| {
                    AudibleError::License(format!("{title_id}: Adrm download missing iv"))
                })?;
                let outcome = decrypt_adrm(DecryptRequest {
                    input: downloaded.path.clone(),
                    output: m4b_path.clone(),
                    audible_key: Some(key),
                    audible_iv: Some(iv),
                    activation_bytes: None,
                    trim,
                })
                .await
                .map_err(|e| AudibleError::Other(anyhow::anyhow!("decrypt Adrm: {e}")))?;
                trimmed = trim.is_some();
                outcome.output
            }
            DrmKind::Widevine => {
                let kid = downloaded.kid.clone().ok_or_else(|| {
                    AudibleError::Widevine(format!("{title_id}: Widevine download missing kid"))
                })?;
                let key = downloaded.cenc_key.clone().ok_or_else(|| {
                    AudibleError::Widevine(format!("{title_id}: Widevine download missing key"))
                })?;
                let outcome = decrypt_cenc(CencDecryptRequest {
                    input: downloaded.path.clone(),
                    output: m4b_path.clone(),
                    kid,
                    key,
                    trim,
                })
                .await
                .map_err(|e| AudibleError::Other(anyhow::anyhow!("decrypt CENC: {e}")))?;
                trimmed = trim.is_some();
                outcome.output
            }
            DrmKind::Mpeg => downloaded.path.clone(),
        }
    } else if downloaded.path != m4b_path {
        if let Some(parent) = m4b_path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        let from = validated_fs_path(&downloaded.path)
            .map_err(|e| AudibleError::Other(anyhow::anyhow!("{e}")))?;
        trimmed = match trim {
            Some(range) => trim_clear_mp4(&from, &m4b_path, range, title_id).await?,
            None => false,
        };
        if !trimmed {
            tokio::fs::rename(&from, &m4b_path).await?;
        }
        m4b_path
    } else {
        downloaded.path.clone()
    };

    let chapters = chapter_info
        .as_ref()
        .map(flatten_chapters)
        .unwrap_or_default();
    let applied = applied.filter(|_| trimmed);
    let mut chapters = chapters_on_the_audio(chapters, applied);
    if options.strip_brand_audio {
        chapters = without_brand_titles(chapters);
    }
    let mut files = vec![FetchedStream {
        content_type: Some("audio/mp4".into()),
        ..stream(scratch, "whole", FetchedFileRole::Whole, &plain_path)?
    }];
    if let Some(cover) = cover_path {
        files.push(stream(scratch, "cover", FetchedFileRole::Cover, &cover)?);
    }
    // A record that failed is logged there; the audio is the fetch.
    let (records, _) = fetch_store_records(&account, title_id, options, &work_dir, scratch).await?;
    files.extend(records);
    if let Some(url) = downloaded.pdf_url.filter(|_| options.download_pdf) {
        // Last in the list: the host opens it once it has the audio.
        files.push(companion_pdf(url));
    }
    Ok(PlainFetch {
        media_kind: bookclerk_plugin_sdk::MediaKind::Audio,
        files,
        chapters: chapters
            .into_iter()
            .map(|(title, start_ms)| bookclerk_plugin_sdk::ChapterMarker { title, start_ms })
            .collect(),
        chapter_kind: bookclerk_plugin_sdk::ChapterKind::Chapters,
        pdf_url: None,
        refreshed_credentials: hand_back_with_cdm(
            &refreshed,
            credentials,
            // Whoever keeps this sign-in would not take it from here.
            account_cdm
                .provisioned()
                .filter(|_| !refresh_kept_elsewhere),
        ),
        // Audible's positions count from the untrimmed start, so the host
        // shifts a synced position by what was cut.
        lead_in_cut_ms: applied.map_or(0, |cut| cut.brand.intro_ms),
        tail_cut_ms: applied.map_or(0, |cut| cut.brand.outro_ms),
    })
}

/// Fetches the chapter metadata and the cover for `title_id`.
///
/// The host re-tags the plain audio, so both are fetched on every fetch. A
/// failed lookup is logged and leaves that piece out rather than failing the
/// fetch.
///
/// # Arguments
///
/// * `account` - Client for the account that owns the title.
/// * `title_id` - Audible ASIN.
/// * `options` - Supplies the bitrate, chapter layout and cover size.
/// * `work_dir` - The title's cache directory; the cover lands here.
///
/// # Returns
///
/// `(chapter_info, cover_path)`, each `None` when its lookup failed or Audible
/// has none.
///
/// # Errors
///
/// Returns an error only when the cover file name cannot be joined to
/// `work_dir` (an invalid `title_id`).
async fn fetch_companions(
    account: &AccountClient,
    title_id: &str,
    options: &DownloadOptions,
    work_dir: &Path,
) -> Result<(Option<Value>, Option<PathBuf>)> {
    let chapter_info = match fetch_chapter_info(
        &account.client,
        &account.marketplace,
        title_id,
        options.quality,
        &options.chapter_layout,
    )
    .await
    {
        Ok(info) => Some(info),
        Err(err) => {
            tracing::warn!(asin = %title_id, error = %err, "guest chapter metadata fetch failed");
            None
        }
    };
    let cover_dest = join_cache_component(work_dir, &format!("{title_id}.cover.jpg"))
        .map_err(|e| AudibleError::Other(anyhow::anyhow!("{e}")))?;
    let cover_path = match download_cover_jpeg(
        &account.client,
        &account.marketplace,
        title_id,
        &options.cover_size,
        &cover_dest,
    )
    .await
    {
        Ok(path) => path,
        Err(err) => {
            tracing::warn!(asin = %title_id, error = %err, "guest cover download failed");
            None
        }
    };
    Ok((chapter_info, cover_path))
}

/// Fetches the store records the host asked for: the account's library
/// record of the title (`save_metadata_json`) and its clips and bookmarks
/// (`download_clips_bookmarks`), each written as JSON under `work_dir`.
///
/// Either failing is logged and leaves that file out. Once Audible
/// throttles the account, nothing more is asked for.
///
/// # Returns
///
/// The files, and the failure when a record could not be fetched: a
/// throttle if there was one, otherwise the first.
///
/// # Errors
///
/// Returns an error only when a file name cannot be joined to `work_dir`
/// (an invalid `title_id`).
async fn fetch_store_records(
    account: &AccountClient,
    title_id: &str,
    options: &DownloadOptions,
    work_dir: &Path,
    scratch: &FetchScratch,
) -> Result<(Vec<FetchedStream>, Option<AudibleError>)> {
    let mut files = Vec::new();
    let mut failed = None;
    if options.save_metadata_json {
        let dest = join_cache_component(work_dir, &format!("{title_id}.metadata.json"))
            .map_err(|e| AudibleError::Other(anyhow::anyhow!("{e}")))?;
        match save_catalog_record(&account.client, &account.marketplace, title_id, &dest).await {
            Ok(Some(path)) => files.push(json_file(
                scratch,
                "catalog-record",
                FetchedFileRole::CatalogRecord,
                &path,
            )?),
            Ok(None) => {}
            Err(err) => {
                tracing::warn!(asin = %title_id, error = %err, "guest catalog record fetch failed");
                if err.is_throttled() {
                    return Ok((files, Some(err)));
                }
                failed = Some(err);
            }
        }
    }
    if options.download_clips_bookmarks {
        let dest = join_cache_component(work_dir, &format!("{title_id}.clips.json"))
            .map_err(|e| AudibleError::Other(anyhow::anyhow!("{e}")))?;
        match save_annotations(&account.client, title_id, &dest).await {
            Ok(Some(path)) => files.push(json_file(
                scratch,
                "annotations",
                FetchedFileRole::Annotations,
                &path,
            )?),
            Ok(None) => {}
            Err(err) => {
                tracing::warn!(asin = %title_id, error = %err, "guest clips and bookmarks fetch failed");
                keep_failure(&mut failed, err);
            }
        }
    }
    Ok((files, failed))
}

/// Keeps `err` in `kept` when it is the one to report: the first failure,
/// or a throttle, which the host must act on.
fn keep_failure(kept: &mut Option<AudibleError>, err: AudibleError) {
    if kept.is_none() || err.is_throttled() {
        *kept = Some(err);
    }
}

/// Answers a fetch of the store records alone (`FetchOptions.recordsOnly`):
/// what [`fetch_store_records`] finds, with no license asked for and no
/// audio downloaded.
///
/// # Errors
///
/// Returns the failure when no record arrived, so the host can tell it
/// from a title without records, and whenever Audible throttles the
/// account or the sign-in is kept fresh elsewhere, which the host acts on.
async fn only_store_records(
    account: &AccountClient,
    title_id: &str,
    options: &DownloadOptions,
    scratch: &FetchScratch,
) -> Result<Vec<FetchedStream>> {
    let work_dir = join_cache_component(scratch.dir(), title_id)
        .map_err(|e| AudibleError::Other(anyhow::anyhow!("{e}")))?;
    tokio::fs::create_dir_all(&work_dir).await?;
    match fetch_store_records(account, title_id, options, &work_dir, scratch).await? {
        (files, Some(err))
            if files.is_empty() || err.is_throttled() || err.is_refresh_kept_elsewhere() =>
        {
            Err(err)
        }
        (files, _) => Ok(files),
    }
}

/// One finished scratch file of the fetch as a streamed reply file.
///
/// # Errors
///
/// Returns an error when the scratch helper refuses the key or path, or the
/// file cannot be read.
fn stream(
    scratch: &FetchScratch,
    key: &str,
    role: FetchedFileRole,
    path: &Path,
) -> Result<FetchedStream> {
    scratch
        .file(key, role, path)
        .map_err(|e| AudibleError::Other(anyhow::anyhow!("fetched file: {e}")))
}

/// A JSON file of the fetch, listed under `role`.
///
/// # Errors
///
/// As [`stream`].
fn json_file(
    scratch: &FetchScratch,
    key: &str,
    role: FetchedFileRole,
    path: &Path,
) -> Result<FetchedStream> {
    Ok(FetchedStream {
        content_type: Some("application/json".into()),
        ..stream(scratch, key, role, path)?
    })
}

/// Turns a clear (not encrypted) MP4 download at `from` into `to` without
/// Audible's brand intro and outro, inside its own file, so scratch holds one
/// copy of the title.
///
/// # Returns
///
/// `true` when `to` now holds the trimmed audio and `from` is gone; `false`
/// when `from` is not an MP4 file (a clear MP3 keeps its branding, as nothing
/// here can cut MPEG audio without re-encoding it), so the caller hands it
/// back as is.
///
/// # Errors
///
/// Returns an error when the MP4 cannot be remuxed (for example, the window
/// leaves no audio).
async fn trim_clear_mp4(from: &Path, to: &Path, range: TrimRange, title_id: &str) -> Result<bool> {
    let (from, to) = (from.to_path_buf(), to.to_path_buf());
    let title = title_id.to_owned();
    tokio::task::spawn_blocking(move || {
        if parse_mp4(&from).is_err() {
            tracing::info!(
                asin = %title,
                "clear download is not MP4; keeping the brand audio, which can't be cut without re-encoding"
            );
            return Ok(false);
        }
        remux_progressive_in_place(
            &from,
            &to,
            &RemuxOptions {
                trim: Some(range),
                track: None,
            },
            &mut CopySamples,
        )
        .map(|()| true)
        .map_err(|e| AudibleError::Other(anyhow::anyhow!("trim clear download: {e}")))
    })
    .await
    .map_err(|e| AudibleError::Other(anyhow::anyhow!("trim task failed: {e}")))?
}

/// What a remux of `source_ms` of audio really cuts of `cut`.
///
/// The window ends where Audible's runtime says the outro starts. When that
/// runtime is longer than the audio, the audio can end before the window
/// does, or right with it: every sample after the intro is kept, the outro
/// among them, and reporting it as cut would shorten the store's timeline
/// for nothing.
///
/// # Arguments
///
/// * `cut` - The cut the remux is asked for.
/// * `source_ms` - Length of the audio before the cut; `None` when it could
///   not be measured.
/// * `title_id` - Audible ASIN, for the log line.
///
/// # Returns
///
/// `cut`, without its outro when the audio ends by the end of the window.
/// Audio that could not be measured is taken as cut the way it was asked.
fn cut_made(cut: BrandCut, source_ms: Option<u64>, title_id: &str) -> BrandCut {
    let Some(end_ms) = cut.range.end_ms.filter(|_| cut.brand.outro_ms > 0) else {
        return cut;
    };
    let Some(source_ms) = source_ms else {
        tracing::warn!(asin = %title_id, "could not measure the audio before trimming it");
        return cut;
    };
    if source_ms > end_ms.saturating_add(TICK_ROUNDING_MS) {
        return cut;
    }
    tracing::info!(
        asin = %title_id,
        source_ms,
        end_ms,
        "the audio ends before Audible's runtime says its outro starts; the outro stays"
    );
    BrandCut {
        brand: BrandDurations {
            outro_ms: 0,
            ..cut.brand
        },
        ..cut
    }
}

/// How far the audio may run past the window and still count as ending with
/// it: one millisecond for rounding the window's end to ticks and one for
/// rounding the audio's ticks to milliseconds.
const TICK_ROUNDING_MS: u64 = 2;

/// Length in milliseconds of the MP4 audio at `path`; `None` when it can't
/// be read as one.
async fn audio_length_ms(path: &Path) -> Option<u64> {
    let path = path.to_path_buf();
    // The parse reads the whole sample table.
    tokio::task::spawn_blocking(move || {
        parse_mp4(&path)
            .ok()
            .map(|mp4| track_duration_ms(&mp4.audio))
    })
    .await
    .ok()
    .flatten()
}

/// The chapters on the timeline of the audio a fetch hands back: moved by
/// `cut` when the audio lost its brand intro and outro (chapters inside the
/// intro fold into the first, those inside the outro go), unchanged
/// otherwise.
fn chapters_on_the_audio(
    chapters: Vec<(String, u64)>,
    cut: Option<BrandCut>,
) -> Vec<(String, u64)> {
    match cut {
        Some(cut) => rebase_chapters_after_brand_trim(&chapters, cut.brand, cut.runtime_ms),
        None => chapters,
    }
}

/// `chapters` without Audible's own name in their titles; one that named
/// nothing else goes.
fn without_brand_titles(chapters: Vec<(String, u64)>) -> Vec<(String, u64)> {
    chapters
        .into_iter()
        .map(|(title, start_ms)| {
            let title = title
                .replace("Audible Studios", "")
                .replace("Audible, Inc.", "");
            (title.trim().to_owned(), start_ms)
        })
        .filter(|(title, _)| !title.is_empty())
        .collect()
}

/// The brand audio a fetch cuts: the remux window, and the durations and
/// runtime it came from, which the chapters are moved by.
#[derive(Debug, Clone, Copy)]
struct BrandCut {
    /// The remux window that keeps the audio between intro and outro.
    range: TrimRange,
    /// Brand intro and outro lengths in milliseconds.
    brand: BrandDurations,
    /// The untrimmed runtime in milliseconds the window was computed from;
    /// `None` when only an intro is cut.
    runtime_ms: Option<u64>,
}

/// The remux window that drops Audible's brand intro and outro.
///
/// Durations come from `chapter_info`; when an outro is set but the runtime
/// is missing or zero, the runtime is probed from the downloaded media on a
/// blocking thread (the parse reads the whole sample table).
///
/// # Arguments
///
/// * `chapter_info` - Audible chapter metadata, when it was fetched.
/// * `media` - The downloaded (possibly still encrypted) MP4.
/// * `title_id` - Audible ASIN, for the log line.
///
/// # Returns
///
/// The cut, or `None` when there is no branding or the runtime stays
/// unknown (trimming only the intro would leave the outro in).
async fn brand_trim(
    chapter_info: Option<&Value>,
    media: &Path,
    title_id: &str,
) -> Option<BrandCut> {
    let brand = chapter_info
        .map(brand_durations_from_chapter_info)
        .unwrap_or_default();
    let mut runtime_ms = chapter_info
        .and_then(runtime_length_ms_from_chapter_info)
        .filter(|ms| *ms > 0);
    if brand.outro_ms > 0 && runtime_ms.is_none() {
        runtime_ms = audio_length_ms(media).await.filter(|probed| *probed > 0);
    }
    let trim = brand_trim_range(brand, runtime_ms);
    if trim.is_none() && !brand.is_empty() {
        tracing::warn!(
            asin = %title_id,
            intro_ms = brand.intro_ms,
            outro_ms = brand.outro_ms,
            "brand outro set but the runtime is unknown; not trimming, so the \
             outro branding is not left on while only the intro is cut"
        );
    }
    trim.map(|range| BrandCut {
        range,
        brand,
        runtime_ms,
    })
}

/// Build credential JSON from an authenticator (optional Widevine CDM bytes).
///
/// # Errors
///
/// Returns an error when the operation fails.
pub fn credentials_json_from_auth(auth: &Authenticator, widevine: Option<&[u8]>) -> Result<Value> {
    let plain = export_authfile_plain_bytes(auth)?;
    let mut obj = serde_json::Map::new();
    obj.insert("authfile_b64".into(), json!(STANDARD.encode(plain)));
    if let Some(wvd) = widevine {
        obj.insert(WIDEVINE_FIELD.into(), json!(STANDARD.encode(wvd)));
    }
    Ok(Value::Object(obj))
}

/// The auth state audible-rs wrote back while one guest call ran (a renewed
/// access token, exchanged cookies), to hand to the host as the account's
/// refreshed credentials. Empty while nothing was refreshed.
#[derive(Clone, Default)]
pub(crate) struct RefreshCapture(Arc<Mutex<Option<Value>>>);

impl RefreshCapture {
    /// [`Self::credentials`] for a reply: refreshed credentials that do not
    /// encode are logged and left out rather than failing a call whose work
    /// already succeeded (the stored credentials still sign in).
    pub(crate) fn hand_back(&self, original: &Value) -> Option<Vec<u8>> {
        self.credentials(original).unwrap_or_else(|err| {
            tracing::warn!(error = %err, "could not hand back refreshed credentials");
            None
        })
    }

    /// The credential bytes to hand back: `original` with its
    /// `authfile_b64` replaced by the refreshed auth state, other fields
    /// (the Widevine CDM) kept; `None` when nothing was refreshed.
    ///
    /// # Errors
    ///
    /// Returns an error when the capture lock was poisoned or the refreshed
    /// state does not encode.
    fn credentials(&self, original: &Value) -> Result<Option<Vec<u8>>> {
        let captured = self
            .0
            .lock()
            .map_err(|_| AudibleError::Auth("refreshed credentials lock poisoned".into()))?
            .take();
        let Some(auth) = captured else {
            return Ok(None);
        };
        let plain = audible_rs::auth::authfile::write(
            &auth,
            audible_rs::auth::authfile::Protection::Plain,
            None,
        )
        .map_err(|e| AudibleError::Auth(e.to_string()))?;
        let mut updated = original.clone();
        let Some(fields) = updated.as_object_mut() else {
            return Err(AudibleError::Auth(
                "credentials are not a JSON object".into(),
            ));
        };
        fields.insert("authfile_b64".into(), json!(STANDARD.encode(plain)));
        credentials_to_bytes(&updated)
            .map(Some)
            .map_err(|e| AudibleError::Auth(e.to_string()))
    }
}

/// The credentials a fetch hands back: a refreshed sign-in
/// ([`RefreshCapture::hand_back`]) and a Widevine CDM the fetch provisioned
/// (`widevine_b64`), so the host seals both with the account and the next
/// fetch neither renews nor provisions again.
///
/// A CDM that would take the credentials over the host's limit
/// ([`MAX_REFRESHED_CREDENTIAL_BYTES`](bookclerk_plugin_sdk::MAX_REFRESHED_CREDENTIAL_BYTES))
/// is left out, so it never costs the account its refreshed sign-in.
///
/// # Arguments
///
/// * `refreshed` - What audible-rs renewed during the fetch.
/// * `original` - The credentials the host sent.
/// * `provisioned` - The CDM the credentials lack, if the fetch got one.
///
/// # Returns
///
/// The whole credentials to store, or `None` when nothing changed.
fn hand_back_with_cdm(
    refreshed: &RefreshCapture,
    original: &Value,
    provisioned: Option<Wvd>,
) -> Option<Vec<u8>> {
    let signed_in = refreshed.hand_back(original);
    let Some(wvd) = provisioned else {
        return signed_in;
    };
    let mut updated = signed_in
        .as_deref()
        .and_then(|bytes| serde_json::from_slice(bytes).ok())
        .unwrap_or_else(|| original.clone());
    let Some(fields) = updated.as_object_mut() else {
        return signed_in;
    };
    fields.insert(WIDEVINE_FIELD.into(), json!(wvd.to_base64()));
    let limit =
        usize::try_from(bookclerk_plugin_sdk::MAX_REFRESHED_CREDENTIAL_BYTES).unwrap_or(usize::MAX);
    match credentials_to_bytes(&updated) {
        Ok(bytes) if bytes.len() <= limit => Some(bytes),
        Ok(bytes) => {
            tracing::warn!(
                bytes = bytes.len(),
                limit,
                "the provisioned device file does not fit in the account's credentials; not kept"
            );
            signed_in
        }
        Err(err) => {
            tracing::warn!(error = %err, "could not hand back the provisioned device file");
            signed_in
        }
    }
}

/// [`authenticator_from_credentials`], with audible-rs's write-back (token
/// refreshes and cookie exchanges) captured instead of lost when the
/// process exits.
///
/// # Errors
///
/// Returns an error when the credentials do not decode.
pub(crate) fn capturing_authenticator(creds: &Value) -> Result<(Authenticator, RefreshCapture)> {
    let mut auth = authenticator_from_credentials(creds)?;
    let capture = RefreshCapture::default();
    let base = auth.export_value();
    let slot = Arc::clone(&capture.0);
    auth.set_write_back_fn(move |value, scope| {
        let slot = Arc::clone(&slot);
        let base = base.clone();
        async move {
            let mut held = slot.lock().map_err(|_| {
                audible_rs::auth::AuthError::InvalidData("refresh capture poisoned".into())
            })?;
            match scope {
                None => *held = Some(value),
                Some(scope) => {
                    let mut current = held.take().unwrap_or(base);
                    audible_rs::auth::merge_auth_json(&mut current, value, &scope)?;
                    *held = Some(current);
                }
            }
            Ok(())
        }
    });
    Ok((auth, capture))
}

/// Rebuilds an [`Authenticator`] from host-unsealed `authfile_b64` JSON (this guest never opens the library DB).
pub(crate) fn authenticator_from_credentials(creds: &Value) -> Result<Authenticator> {
    let b64 = creds
        .get("authfile_b64")
        .and_then(Value::as_str)
        .ok_or_else(|| AudibleError::Auth("credentials missing authfile_b64".into()))?;
    let bytes = STANDARD
        .decode(b64)
        .map_err(|e| AudibleError::Auth(format!("invalid authfile_b64: {e}")))?;
    Authenticator::load_from_bytes(&bytes, None)
        .map_err(|e| AudibleError::Auth(format!("failed to decode audible auth: {e}")))
}

/// Flattens Audible `chapter_info` into `(title, start_ms)` pairs, sorted and deduped by start.
fn flatten_chapters(info: &Value) -> Vec<(String, u64)> {
    let mut out = Vec::new();
    if let Some(arr) = info.get("chapters").and_then(Value::as_array) {
        flatten_chapter_nodes(arr, &mut out);
    }
    out.sort_by_key(|(_, start)| *start);
    out.dedup_by_key(|(_, start)| *start);
    out
}

/// Depth-first walk of nested `chapters` arrays, emitting each node's title and start offset.
fn flatten_chapter_nodes(nodes: &[Value], out: &mut Vec<(String, u64)>) {
    for node in nodes {
        if let Some(nested) = node.get("chapters").and_then(Value::as_array) {
            flatten_chapter_nodes(nested, out);
        }
        let Some(title) = node.get("title").and_then(Value::as_str) else {
            continue;
        };
        let start_ms = node
            .get("start_offset_ms")
            .and_then(Value::as_u64)
            .or_else(|| {
                node.get("start_offset_ms")
                    .and_then(Value::as_i64)
                    .filter(|v| *v >= 0)
                    .map(|v| v as u64)
            })
            .or_else(|| node.get("startOffsetMs").and_then(Value::as_u64))
            .unwrap_or(0);
        if !title.trim().is_empty() {
            out.push((title.trim().to_string(), start_ms));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cdm::{DeviceService, OwnDevice};
    use serde_json::json;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[test]
    fn only_a_refused_refresh_token_counts_as_a_lost_sign_in() {
        use audible_rs::api::client::ApiError;
        use bookclerk_plugin_sdk::http::StatusCode;
        for status in [
            StatusCode::BAD_REQUEST,
            StatusCode::UNAUTHORIZED,
            StatusCode::FORBIDDEN,
        ] {
            assert!(
                matches!(
                    refresh_error(ApiError::TokenRefresh(status)),
                    AudibleError::Auth(_)
                ),
                "{status} refuses the refresh token"
            );
        }
        assert!(matches!(
            refresh_error(ApiError::NoRefreshToken),
            AudibleError::Auth(_)
        ));
        for status in [
            StatusCode::REQUEST_TIMEOUT,
            StatusCode::TOO_MANY_REQUESTS,
            StatusCode::INTERNAL_SERVER_ERROR,
            StatusCode::SERVICE_UNAVAILABLE,
        ] {
            assert!(
                !matches!(
                    refresh_error(ApiError::TokenRefresh(status)),
                    AudibleError::Auth(_)
                ),
                "{status} is a passing failure"
            );
        }
    }

    fn account_for(server: &MockServer) -> AccountClient {
        let auth = Authenticator::from_value(json!({
            "country_code": "us",
            "identity": {"customer_id": "amzn1.account.TEST"},
            "bearer": {
                "access_token": "Atna|synthetic",
                "refresh_token": "Atnr|synthetic",
                "expires": 9999999999.0
            }
        }))
        .unwrap();
        let url = url::Url::parse(&server.uri()).unwrap();
        let client = Client::builder(auth)
            .api_base_override(url.clone())
            .auth_base_override(url)
            .build()
            .unwrap();
        AccountClient {
            client: std::sync::Arc::new(client),
            account_id: "amzn1.account.TEST".into(),
            marketplace: "us".into(),
        }
    }

    /// Credentials whose access token expires at `expires` (Unix seconds).
    fn creds_expiring(expires: f64) -> Value {
        let auth = Authenticator::from_value(json!({
            "country_code": "us",
            "identity": {"customer_id": "amzn1.account.TEST"},
            "bearer": {
                "access_token": "Atna|current",
                "refresh_token": "Atnr|synthetic",
                "expires": expires
            }
        }))
        .unwrap();
        credentials_json_from_auth(&auth, None).unwrap()
    }

    #[test]
    fn a_kept_elsewhere_call_refuses_an_expired_token_before_it_starts() {
        let (auth, _) = capturing_authenticator(&creds_expiring(1.0)).unwrap();
        let err = client_for(auth, true).err().unwrap();
        assert!(err.is_refresh_kept_elsewhere(), "{err}");
        assert!(internal(err).is_refresh_kept_elsewhere());
        // Its own sign-in: the client may refresh it.
        let (auth, _) = capturing_authenticator(&creds_expiring(1.0)).unwrap();
        assert!(client_for(auth, false).is_ok());
    }

    #[tokio::test]
    async fn a_kept_elsewhere_client_never_asks_audible_for_a_token() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/auth/token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "access_token": "Atna|renewed",
                "expires_in": 3600
            })))
            .expect(0)
            .mount(&server)
            .await;
        let (auth, refreshed) = capturing_authenticator(&creds_expiring(9_999_999_999.0)).unwrap();
        let client = Client::builder(auth)
            .auth_base_override(url::Url::parse(&server.uri()).unwrap())
            .forbid_token_refresh(true)
            .build()
            .unwrap();
        let err = client.force_refresh_access_token().await.unwrap_err();
        assert!(AudibleError::from(err).is_refresh_kept_elsewhere());
        assert!(refreshed
            .hand_back(&creds_expiring(9_999_999_999.0))
            .is_none());
    }

    #[tokio::test]
    async fn a_keeper_refreshes_only_inside_the_window_and_reports_the_expiry() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/auth/token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "access_token": "Atna|renewed",
                "expires_in": 3600
            })))
            .expect(1)
            .mount(&server)
            .await;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs_f64();
        // Twenty minutes left, asked with a thirty-minute window: renewed.
        let creds = creds_expiring(now + 20.0 * 60.0);
        let (auth, refreshed) = capturing_authenticator(&creds).unwrap();
        let client = Client::builder(auth)
            .auth_base_override(url::Url::parse(&server.uri()).unwrap())
            .build()
            .unwrap();
        let (renewed, expires) = client
            .refresh_access_token_within(30.0 * 60.0)
            .await
            .unwrap();
        assert!(renewed);
        assert!(expires.unwrap() > now + 50.0 * 60.0);
        let handed: Value = serde_json::from_slice(&refreshed.hand_back(&creds).unwrap()).unwrap();
        let after = authenticator_from_credentials(&handed)
            .unwrap()
            .export_value();
        assert_eq!(after["bearer"]["access_token"], "Atna|renewed");
        // An hour left now: nothing is asked of Audible.
        let (renewed, _) = client
            .refresh_access_token_within(30.0 * 60.0)
            .await
            .unwrap();
        assert!(!renewed);
        assert!(refreshed.hand_back(&creds).is_none());
    }

    #[tokio::test]
    async fn a_fresh_sign_in_is_reported_without_a_refresh() {
        let far = 9_999_999_999.0;
        let creds = creds_expiring(far);
        let result = guest_refresh_credentials(&creds, 30 * 60 * 1000)
            .await
            .unwrap();
        assert!(result.refreshed_credentials.is_none());
        assert_eq!(result.valid_until_unix_ms, Some(9_999_999_999_000));
    }

    #[tokio::test]
    async fn a_token_refresh_is_handed_back_as_refreshed_credentials() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/auth/token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "access_token": "Atna|renewed",
                "expires_in": 3600
            })))
            .expect(1)
            .mount(&server)
            .await;
        let original = Authenticator::from_value(json!({
            "country_code": "us",
            "identity": {"customer_id": "amzn1.account.TEST"},
            "bearer": {
                "access_token": "Atna|stale",
                "refresh_token": "Atnr|synthetic",
                "expires": 1.0
            }
        }))
        .unwrap();
        let creds = credentials_json_from_auth(&original, Some(b"cdm")).unwrap();
        let (auth, refreshed) = capturing_authenticator(&creds).unwrap();
        let url = url::Url::parse(&server.uri()).unwrap();
        let client = Client::builder(auth)
            .auth_base_override(url)
            .build()
            .unwrap();
        // Nothing refreshed yet: nothing to hand back.
        assert!(refreshed.clone().credentials(&creds).unwrap().is_none());
        client.force_refresh_access_token().await.unwrap();

        let bytes = refreshed.credentials(&creds).unwrap().unwrap();
        let handed: Value = serde_json::from_slice(&bytes).unwrap();
        // The CDM rides along unchanged; the auth file carries the new token.
        assert_eq!(handed["widevine_b64"], creds["widevine_b64"]);
        let renewed = authenticator_from_credentials(&handed)
            .unwrap()
            .export_value();
        assert_eq!(renewed["bearer"]["access_token"], "Atna|renewed");
        assert_eq!(renewed["bearer"]["refresh_token"], "Atnr|synthetic");
        // Taken once: a later call with no refresh hands nothing back.
        assert!(refreshed.credentials(&creds).unwrap().is_none());
        assert!(refreshed.hand_back(&creds).is_none());

        // A refresh that cannot be encoded is left out, not an error.
        let broken = RefreshCapture(Arc::new(Mutex::new(Some(json!({"bearer": {}})))));
        assert!(broken.hand_back(&json!(["not", "an", "object"])).is_none());
    }

    /// A fetch scratch folder for a test title under `tmp`.
    fn scratch_in(tmp: &Path) -> FetchScratch {
        FetchScratch::open_in(
            tmp,
            &bookclerk_plugin_sdk::FetchTitleParams {
                title_id: "B0BOOK0001".into(),
                ..Default::default()
            },
        )
        .unwrap()
    }

    #[test]
    fn trimmed_books_lose_audibles_name_from_their_chapters() {
        let chapters = vec![
            ("Audible Studios".to_owned(), 0),
            ("Audible, Inc. Presents".to_owned(), 5),
            ("Chapter 1".to_owned(), 9),
        ];
        assert_eq!(
            without_brand_titles(chapters),
            [("Presents".to_owned(), 5), ("Chapter 1".to_owned(), 9)]
        );
    }

    /// Fetches `B0BOOK0001` over the Widevine path from a store that hands
    /// out a plain MP3, provisioning at `service`.
    async fn fetch_over_widevine(
        creds: &Value,
        service: DeviceService,
        own_device: Option<OwnDevice>,
        refresh_kept_elsewhere: bool,
    ) -> PlainFetch {
        let store = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/1.0/content/B0BOOK0001/licenserequest"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "content_license": {
                    "status_code": "Granted",
                    "drm_type": "Mpeg",
                    "content_metadata": {"content_url": {
                        "offline_url": format!("{}/audio.mp3", store.uri())
                    }}
                }
            })))
            .expect(1)
            .mount(&store)
            .await;
        Mock::given(method("GET"))
            .and(path("/audio.mp3"))
            .respond_with(
                ResponseTemplate::new(200).set_body_raw(b"not really audio".to_vec(), "audio/mpeg"),
            )
            .mount(&store)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let scratch = scratch_in(dir.path());
        let options = DownloadOptions {
            widevine: true,
            device_service: service,
            own_device,
            ..DownloadOptions::default()
        };
        let base = url::Url::parse(&store.uri()).unwrap();
        TEST_BASE
            .scope(
                base,
                guest_fetch_title(
                    creds,
                    "B0BOOK0001",
                    &scratch,
                    &options,
                    false,
                    refresh_kept_elsewhere,
                ),
            )
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn a_fetch_uses_the_operators_own_cdm_and_hands_none_back() {
        use crate::cdm::tests::{credentials, DEVICE_FILE};
        let own = OwnDevice::from_secrets(&json!({
            crate::OWN_DEVICE_SETTING: STANDARD.encode(DEVICE_FILE)
        }));
        // The account has no device and no service may be asked.
        let creds = credentials("SERIAL-OWN-FETCH");
        let fetched = fetch_over_widevine(&creds, DeviceService::Off, own, false).await;
        assert!(fetched.refreshed_credentials.is_none());
    }

    #[tokio::test]
    async fn a_fetch_hands_back_the_cdm_it_provisioned_and_then_uses_it() {
        use crate::cdm::tests::{allowed, credentials, provider_answering, DEVICE_FILE};
        let answer = ResponseTemplate::new(200).set_body_bytes(DEVICE_FILE);
        let provider = provider_answering(answer, 1).await;
        let creds = credentials("SERIAL-FETCH");
        let first = fetch_over_widevine(&creds, allowed(&provider.uri()), None, false).await;
        let handed: Value =
            serde_json::from_slice(&first.refreshed_credentials.expect("the CDM is handed back"))
                .unwrap();
        assert_eq!(handed["widevine_b64"], STANDARD.encode(DEVICE_FILE));
        assert_eq!(handed["authfile_b64"], creds["authfile_b64"]);

        // With the CDM kept, nothing is provisioned and nothing changes.
        let second = fetch_over_widevine(&handed, DeviceService::Off, None, false).await;
        assert!(second.refreshed_credentials.is_none());
        // An account another install keeps is not handed back to this one.
        let elsewhere = fetch_over_widevine(&creds, allowed(&provider.uri()), None, true).await;
        assert!(elsewhere.refreshed_credentials.is_none());
    }

    #[test]
    fn a_provisioned_cdm_joins_a_refreshed_sign_in_and_never_costs_it() {
        let renewed = json!({
            "country_code": "us",
            "bearer": {"access_token": "Atna|renewed", "refresh_token": "Atnr|x", "expires": 1.0}
        });
        let captured = || RefreshCapture(Arc::new(Mutex::new(Some(renewed.clone()))));
        let token = |bytes: &[u8]| {
            let creds: Value = serde_json::from_slice(bytes).unwrap();
            authenticator_from_credentials(&creds)
                .unwrap()
                .export_value()["bearer"]["access_token"]
                .clone()
        };
        let creds = creds_expiring(1.0);
        let wvd = crate::cdm::tests::device_file();
        let both = hand_back_with_cdm(&captured(), &creds, Some(wvd.clone())).unwrap();
        assert_eq!(token(&both), "Atna|renewed");
        let fields: Value = serde_json::from_slice(&both).unwrap();
        assert_eq!(fields["widevine_b64"], wvd.to_base64());

        // Credentials with no room left keep the sign-in and drop the CDM.
        let mut full = creds;
        let limit = usize::try_from(bookclerk_plugin_sdk::MAX_REFRESHED_CREDENTIAL_BYTES).unwrap();
        full["other"] = json!("x".repeat(limit - 1200));
        let kept = hand_back_with_cdm(&captured(), &full, Some(wvd.clone())).unwrap();
        assert_eq!(token(&kept), "Atna|renewed");
        let fields: Value = serde_json::from_slice(&kept).unwrap();
        assert!(fields.get("widevine_b64").is_none());

        assert!(hand_back_with_cdm(&RefreshCapture::default(), &full, None).is_none());
        let not_fields = json!(["not", "an", "object"]);
        assert!(hand_back_with_cdm(&RefreshCapture::default(), &not_fields, Some(wvd)).is_none());
    }

    #[tokio::test]
    async fn companions_keep_the_chapters_when_the_cover_fails() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/1.0/content/B0BOOK0001/metadata"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "content_metadata": {"chapter_info": {
                    "brandIntroDurationMs": 2000,
                    "chapters": [{"title": "One", "start_offset_ms": 0}]
                }}
            })))
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let (chapters, cover) = fetch_companions(
            &account_for(&server),
            "B0BOOK0001",
            &DownloadOptions::default(),
            dir.path(),
        )
        .await
        .unwrap();
        assert_eq!(
            flatten_chapters(&chapters.unwrap()),
            [("One".to_string(), 0)]
        );
        assert!(cover.is_none());
    }

    #[tokio::test]
    async fn the_library_record_is_handed_back_only_when_asked() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/1.0/library/B0BOOK0001"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "item": {"asin": "B0BOOK0001", "title": "A Book"}
            })))
            .expect(1)
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let scratch = scratch_in(dir.path());
        let account = account_for(&server);
        let (none, _) = fetch_store_records(
            &account,
            "B0BOOK0001",
            &DownloadOptions::default(),
            scratch.dir(),
            &scratch,
        )
        .await
        .unwrap();
        assert!(none.is_empty(), "nothing asked, nothing fetched");

        let asked = DownloadOptions {
            save_metadata_json: true,
            ..DownloadOptions::default()
        };
        let (mut files, failed) =
            fetch_store_records(&account, "B0BOOK0001", &asked, scratch.dir(), &scratch)
                .await
                .unwrap();
        assert!(failed.is_none());
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].role, FetchedFileRole::CatalogRecord);
        assert_eq!(files[0].key, "catalog-record");
        let mut body = Vec::new();
        tokio::io::AsyncReadExt::read_to_end(
            &mut std::mem::take(&mut files[0].body).open().await.unwrap(),
            &mut body,
        )
        .await
        .unwrap();
        let written: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(written, json!({"asin": "B0BOOK0001", "title": "A Book"}));
    }

    #[tokio::test]
    async fn a_failed_library_record_leaves_the_fetch_alone() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/1.0/library/B0BOOK0001"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let asked = DownloadOptions {
            save_metadata_json: true,
            ..DownloadOptions::default()
        };
        let scratch = scratch_in(dir.path());
        let (files, failed) = fetch_store_records(
            &account_for(&server),
            "B0BOOK0001",
            &asked,
            scratch.dir(),
            &scratch,
        )
        .await
        .unwrap();
        assert!(files.is_empty());
        assert!(failed.is_some());
    }

    /// A records-only fetch asks for the records and nothing else (the mock
    /// server answers 404 to any other request, and expects none), and
    /// fails only when none of them arrived.
    #[tokio::test]
    async fn a_records_only_fetch_touches_no_audio() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/1.0/library/B0BOOK0001"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "item": {"asin": "B0BOOK0001"}
            })))
            .expect(1)
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let scratch = scratch_in(dir.path());
        let account = account_for(&server);
        let asked = DownloadOptions {
            save_metadata_json: true,
            ..DownloadOptions::default()
        };
        let files = only_store_records(&account, "B0BOOK0001", &asked, &scratch)
            .await
            .unwrap();
        let roles: Vec<_> = files.iter().map(|file| file.role).collect();
        assert_eq!(roles, [FetchedFileRole::CatalogRecord]);
        assert_eq!(server.received_requests().await.unwrap().len(), 1);

        let missing = only_store_records(&account, "B0BOOK0002", &asked, &scratch).await;
        assert!(missing.is_err(), "the store did not answer");
    }

    /// HTTP 429 is a throttle the host hears of, whatever its body says,
    /// and nothing more is asked for after it.
    #[tokio::test]
    async fn a_throttled_records_only_fetch_says_so() {
        let server = MockServer::start().await;
        Mock::given(path("/1.0/library/B0BOOK0001"))
            .respond_with(ResponseTemplate::new(429).set_body_json(json!({"message": "Slow down"})))
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let asked = DownloadOptions {
            save_metadata_json: true,
            download_clips_bookmarks: true,
            ..DownloadOptions::default()
        };
        let scratch = scratch_in(dir.path());
        let account = account_for(&server);
        let (files, failed) =
            fetch_store_records(&account, "B0BOOK0001", &asked, scratch.dir(), &scratch)
                .await
                .unwrap();
        assert!(files.is_empty());
        assert!(failed.is_some_and(|err| err.is_throttled()));
        let out = only_store_records(&account, "B0BOOK0001", &asked, &scratch).await;
        assert!(out.is_err_and(|err| err.is_throttled()));
    }

    /// A throttle is reported over a failure before it; any other failure
    /// is not reported over the first.
    #[test]
    fn a_throttle_outranks_an_earlier_failure() {
        let failure = |text: &str| AudibleError::Sync(text.into());
        let mut kept = None;
        keep_failure(&mut kept, failure("first"));
        keep_failure(&mut kept, failure("second"));
        assert!(kept.as_ref().unwrap().to_string().contains("first"));
        keep_failure(&mut kept, AudibleError::Throttled("429".into()));
        assert!(kept.unwrap().is_throttled());
    }

    #[tokio::test]
    async fn companions_keep_the_cover_when_the_chapters_fail() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/1.0/catalog/products/B0BOOK0001"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "product": {"product_images": {
                    "500": format!("{}/images/B0BOOK0001._SL500_.jpg", server.uri())
                }}
            })))
            .mount(&server)
            .await;
        let jpeg = vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10, b'J', b'F', b'I', b'F'];
        Mock::given(method("GET"))
            .and(path("/images/B0BOOK0001._SL500_.jpg"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "image/jpeg")
                    .set_body_bytes(jpeg.clone()),
            )
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let (chapters, cover) = fetch_companions(
            &account_for(&server),
            "B0BOOK0001",
            &DownloadOptions::default(),
            dir.path(),
        )
        .await
        .unwrap();
        assert!(chapters.is_none());
        let cover = cover.expect("cover downloaded");
        // The cover path comes back canonical (on macOS the temp dir sits
        // behind the `/var` -> `/private/var` link).
        assert_eq!(
            cover,
            dir.path()
                .canonicalize()
                .unwrap()
                .join("B0BOOK0001.cover.jpg")
        );
        assert_eq!(std::fs::read(&cover).unwrap(), jpeg);
    }

    #[tokio::test]
    async fn companions_are_dropped_when_audible_has_none() {
        let server = MockServer::start().await;
        let dir = tempfile::tempdir().unwrap();
        let (chapters, cover) = fetch_companions(
            &account_for(&server),
            "B0BOOK0001",
            &DownloadOptions::default(),
            dir.path(),
        )
        .await
        .unwrap();
        assert!(chapters.is_none());
        assert!(cover.is_none());
    }

    /// The trim window as `(start, end)` for `info` against `media`.
    async fn window(info: Option<&Value>, media: &Path) -> Option<(u64, Option<u64>)> {
        brand_trim(info, media, "B0BOOK0001")
            .await
            .map(|t| (t.range.start_ms, t.range.end_ms))
    }

    #[tokio::test]
    async fn brand_trim_cuts_the_intro_and_needs_a_runtime_for_the_outro() {
        let missing = Path::new("/nonexistent/download.aaxc");
        assert_eq!(window(None, missing).await, None);
        assert_eq!(
            window(Some(&json!({"brand_intro_duration_ms": 4000})), missing).await,
            Some((4000, None))
        );
        let outro = json!({"brand_intro_duration_ms": 4000, "brand_outro_duration_ms": 3000});
        assert_eq!(window(Some(&outro), missing).await, None);
        let with_runtime = json!({
            "brand_intro_duration_ms": 4000,
            "brand_outro_duration_ms": 3000,
            "runtime_length_ms": 60000
        });
        assert_eq!(
            window(Some(&with_runtime), missing).await,
            Some((4000, Some(57000)))
        );
    }

    #[tokio::test]
    async fn trimmed_audio_moves_its_chapters_once() {
        let info = json!({
            "brand_intro_duration_ms": 4000,
            "brand_outro_duration_ms": 3000,
            "runtime_length_ms": 60000
        });
        let cut = brand_trim(Some(&info), Path::new("/nonexistent/x.aaxc"), "B0BOOK0001").await;
        let chapters = vec![
            ("Opening Credits".to_owned(), 0),
            ("One".to_owned(), 30_000),
            ("Outro".to_owned(), 58_000),
        ];
        assert_eq!(
            chapters_on_the_audio(chapters.clone(), cut),
            vec![
                ("Opening Credits".to_owned(), 0),
                ("One".to_owned(), 26_000)
            ]
        );
        assert_eq!(chapters_on_the_audio(chapters.clone(), None), chapters);
    }

    #[tokio::test]
    async fn a_clear_mp4_download_loses_its_brand_audio() {
        let dir = tempfile::tempdir().unwrap();
        let from = dir.path().join("clear.m4a");
        let fixture = bookclerk_mp4::fixture::ProgressiveFixture::with_generated_samples(87);
        fixture.write(&from).unwrap();
        let whole = fixture.duration_ms();
        let to = dir.path().join("out.m4b");
        let range = TrimRange {
            start_ms: whole / 4,
            end_ms: Some(whole - whole / 4),
        };
        assert!(trim_clear_mp4(&from, &to, range, "B0BOOK0001")
            .await
            .unwrap());
        let kept = track_duration_ms(&parse_mp4(&to).unwrap().audio);
        assert!(kept < whole, "{kept} of {whole} ms kept");

        let mp3 = dir.path().join("clear.mp3");
        std::fs::write(&mp3, b"ID3\x04\0\0\0\0\0\0").unwrap();
        let untouched = dir.path().join("mp3.m4b");
        assert!(!trim_clear_mp4(&mp3, &untouched, range, "B0BOOK0001")
            .await
            .unwrap());
        assert!(!untouched.exists());
    }

    #[tokio::test]
    async fn an_outro_the_audio_ends_before_is_not_reported_as_cut() {
        let dir = tempfile::tempdir().unwrap();
        let from = dir.path().join("clear.m4a");
        let fixture = bookclerk_mp4::fixture::ProgressiveFixture::with_generated_samples(87);
        let whole = fixture.duration_ms();
        let (intro, outro) = (whole / 8, whole / 8);
        let chapters = vec![
            ("One".to_owned(), 0),
            ("Outro".to_owned(), whole - outro / 2),
        ];
        // The runtime Audible reports, whether the outro is really cut, and
        // the chapters left on the audio.
        for (runtime, expected, left) in [
            (whole, outro, 1),
            // The audio ends exactly where the window does.
            (whole + outro, 0, 2),
            (whole + 2 * outro, 0, 2),
        ] {
            // The trim uses its input up.
            fixture.write(&from).unwrap();
            let info = json!({
                "brand_intro_duration_ms": intro,
                "brand_outro_duration_ms": outro,
                "runtime_length_ms": runtime
            });
            let cut = brand_trim(Some(&info), &from, "B0BOOK0001").await.unwrap();
            let made = cut_made(cut, audio_length_ms(&from).await, "B0BOOK0001");
            let to = dir.path().join(format!("{runtime}.m4b"));
            assert!(trim_clear_mp4(&from, &to, cut.range, "B0BOOK0001")
                .await
                .unwrap());
            assert_eq!(made.brand.intro_ms, intro, "{runtime}");
            assert_eq!(made.brand.outro_ms, expected, "{runtime}");
            assert_eq!(
                chapters_on_the_audio(chapters.clone(), Some(made)).len(),
                left,
                "{runtime}"
            );
        }
        // Audio that cannot be measured is taken as cut the way it was asked.
        let info = json!({"brand_outro_duration_ms": outro, "runtime_length_ms": whole});
        let cut = brand_trim(Some(&info), &from, "B0BOOK0001").await.unwrap();
        let made = cut_made(
            cut,
            audio_length_ms(Path::new("/nonexistent/x.m4b")).await,
            "B0BOOK0001",
        );
        assert_eq!(made.brand.outro_ms, outro);
    }

    #[tokio::test]
    async fn brand_trim_probes_the_media_when_the_runtime_is_missing_or_zero() {
        let dir = tempfile::tempdir().unwrap();
        let media = dir.path().join("download.m4b");
        let fixture = bookclerk_mp4::fixture::ProgressiveFixture::with_generated_samples(87);
        fixture.write(&media).unwrap();
        let runtime = fixture.duration_ms();
        assert!(runtime > 500, "fixture runtime {runtime} ms");
        let expected = Some((0, Some(runtime - 500)));
        let no_runtime = json!({"brand_outro_duration_ms": 500});
        assert_eq!(window(Some(&no_runtime), &media).await, expected);
        let zero_runtime = json!({"brand_outro_duration_ms": 500, "runtime_length_ms": 0});
        assert_eq!(window(Some(&zero_runtime), &media).await, expected);
    }

    #[tokio::test]
    async fn login_start_serves_its_pages_through_the_host_and_tracks_the_session() {
        let path = "/api/portal/sign-in/0123456789abcdef0123456789abcdef";
        let params = LoginParams {
            marketplace: " UK ".into(),
            label: Some("Main".into()),
            sign_in: bookclerk_plugin_sdk::SignInOffer {
                path: path.into(),
                origin: None,
            },
            timeout_secs: Some(5),
            ..LoginParams::default()
        };
        let (session_id, url) = guest_login_start(&params).await.unwrap();
        assert!(url.starts_with(path) && !url.ends_with('/'), "{url}");
        let page = guest_login_request(SignInRequest {
            session_id: session_id.clone(),
            method: "GET".into(),
            target: url.clone(),
            headers: vec![OriginHeader {
                name: "accept".into(),
                value: "text/html".into(),
            }],
            body: Vec::new(),
        })
        .await
        .unwrap();
        assert_eq!(page.status, 200);
        let body = String::from_utf8_lossy(&page.body);
        assert!(body.contains("__start"), "{body}");
        // The library writes the form from this, and accepts it as it is.
        let [form] = page.form.as_slice() else {
            panic!("no form");
        };
        bookclerk_plugin_abi::sign_in::check_sign_in_form(form, path).unwrap();
        assert_eq!(form.fields[0].value.as_deref(), Some("uk"));
        assert_eq!(form.fields[2].kind, SignInFieldKind::Password);
        let unknown = guest_login_request(SignInRequest {
            session_id: "no-such-session".into(),
            method: "GET".into(),
            target: url,
            headers: Vec::new(),
            body: Vec::new(),
        })
        .await;
        assert!(unknown.is_err());
        let pending = pending_logins()
            .lock()
            .unwrap()
            .remove(&session_id)
            .unwrap();
        assert_eq!(pending.label.as_deref(), Some("Main"));
        pending.handle.abort();
        assert!(guest_login_complete(&session_id).await.is_err());
    }
}
