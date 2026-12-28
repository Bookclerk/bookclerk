//! OIDC/OAuth relying party (identity broker) for first-party User login.
//!
//! Bookclerk remains the authorization server for Audiobookshelf. These routes
//! consume upstream IdPs, JIT/link Users, and mint portal sessions. The Operator
//! account is never an OAuth subject.

use crate::openapi::{Access, RouteGroup};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use utoipa_axum::{router::OpenApiRouter, routes};

use axum::extract::{Form, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use axum::Json;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use bookclerk_config::{
    allowlist_permits, email_domain_allowed, oidc_apple_private_key_env_key,
    oidc_client_secret_env_key, oidc_secret_store_name, oidc_transaction_cookie_flags,
    resolve_mapped_role, OidcBrokerConfig, OidcProviderConfig, OidcProvisionMode,
};
use bookclerk_library::{
    build_sealed_record, hash_token, secret_account_type, secret_kind, EncryptedSecretRecord,
    LibraryError, OidcRpState, SecretStore, UserRecord, UserRole, UserStatus,
};
use chrono::{Duration as ChronoDuration, Utc};
use rand::Rng;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::api::AppState;
use crate::auth::{
    cookie_value, issue_elevation, issue_portal_session, require_portal_identity,
    resolve_portal_caller_identity, too_many_requests, CallerRefusal, ClientIp,
};
use crate::oidc_verify::{
    apple_client_secret_jwt, github_verified_email, json_subject, verify_id_token, UpstreamProfile,
};
use bookclerkd_core::account_throttle::SignInAccount;
use openidconnect::core::{CoreJwsSigningAlgorithm, CoreProviderMetadata};

/// Maximum OIDC providers an operator may configure (enforced while deserializing).
#[doc(hidden)]
pub const MAX_OIDC_PROVIDERS: usize = 16;

/// Deserialize `providers` and fail as soon as the sequence exceeds [`MAX_OIDC_PROVIDERS`].
fn deserialize_bounded_oidc_providers<'de, D>(
    deserializer: D,
) -> Result<Vec<OidcProviderPut>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    use serde::de::{Error, SeqAccess, Visitor};
    use std::fmt;

    struct BoundedVisitor;

    impl<'de> Visitor<'de> for BoundedVisitor {
        type Value = Vec<OidcProviderPut>;

        fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
            write!(f, "at most {MAX_OIDC_PROVIDERS} identity providers")
        }

        fn visit_seq<A>(self, mut seq: A) -> Result<Self::Value, A::Error>
        where
            A: SeqAccess<'de>,
        {
            let hint = seq.size_hint().unwrap_or(0).min(MAX_OIDC_PROVIDERS);
            let mut out = Vec::with_capacity(hint);
            while let Some(item) = seq.next_element::<OidcProviderPut>()? {
                if out.len() >= MAX_OIDC_PROVIDERS {
                    return Err(A::Error::custom(format!(
                        "at most {MAX_OIDC_PROVIDERS} identity providers"
                    )));
                }
                out.push(item);
            }
            Ok(out)
        }
    }

    deserializer.deserialize_seq(BoundedVisitor)
}

/// Browser-bound OIDC login transaction (must match `state` on callback).
#[doc(hidden)]
pub const OIDC_TX_COOKIE: &str = "bookclerk_oidc_tx";

/// 303 See Other so Apple `form_post` (POST) failures become GET at the SPA.
#[doc(hidden)]
pub fn sso_error_redirect(location: &'static str) -> Response {
    Redirect::to(location).into_response()
}

/// RP routes (`/api/auth/oidc/*`): the login flow is public (handlers check
/// the session where they need one); broker settings need the operator or an
/// Owner.
///
/// # Returns
///
/// The public group, then the settings group.
// Out of line so it is optimized apart from `api::route_groups`.
#[inline(never)]
#[doc(hidden)]
pub fn route_groups() -> Vec<RouteGroup> {
    let public = OpenApiRouter::new()
        .routes(routes!(list_providers))
        .routes(routes!(list_identities))
        .routes(routes!(login_start))
        .routes(routes!(elevate_start))
        .routes(routes!(callback_get, callback_post));
    // An Owner may read the providers; changing them needs the operator
    // (or an elevated Owner), since a wrong provider lets an outside account
    // sign in.
    let config = OpenApiRouter::new().routes(routes!(get_oidc_config));
    let config_write = OpenApiRouter::new().routes(routes!(put_oidc_config));
    vec![
        RouteGroup::new(public, Access::Public),
        RouteGroup::new(config, Access::OperatorOrOwner),
        RouteGroup::new(config_write, Access::Operator),
    ]
}

#[derive(Debug, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
/// Optional `?provider=` query on login and elevate starts.
#[doc(hidden)]
pub struct ProviderQuery {
    /// IdP id to start; omitted when the caller has only one enabled provider.
    pub provider: Option<String>,
}

/// Lists enabled IdPs for the login picker (id and display name only).
#[utoipa::path(
    get,
    path = "/api/auth/oidc/providers",
    responses(
        (status = 200, description = "Enabled identity providers (id and name).", body = OidcProvidersResponse),
    ),
)]
#[doc(hidden)]
pub async fn list_providers(State(state): State<Arc<AppState>>) -> Json<OidcProvidersResponse> {
    let cfg = state.config.read().await;
    let providers = cfg
        .auth
        .oidc
        .enabled_providers()
        .into_iter()
        .map(crate::auth::SigninOidcProvider::from_config)
        .collect();
    Json(OidcProvidersResponse {
        enabled: cfg.auth.oidc.enabled,
        providers,
    })
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
/// JSON body for `GET /api/auth/oidc/providers`.
pub struct OidcProvidersResponse {
    /// Whether the OIDC broker is switched on at all.
    #[schema(example = true)]
    pub enabled: bool,
    /// Providers enabled in configuration, in configuration order (empty while the broker is off).
    pub providers: Vec<crate::auth::SigninOidcProvider>,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
/// JSON body for `GET /api/auth/oidc/identities`.
pub struct LinkedIdentitiesResponse {
    /// Every sign-in identity linked to the caller's user, the local one included.
    pub identities: Vec<LinkedIdentity>,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
/// One sign-in identity linked to a user.
pub struct LinkedIdentity {
    /// Identity-broker id (`local`, `oidc:google`, …).
    #[schema(example = "oidc:google")]
    pub provider: String,
    /// Provider-stable subject.
    #[schema(example = "118234509876543210987")]
    pub external_user_id: String,
    /// Operator-facing label, when the provider supplied one.
    #[schema(example = "sam@example.com")]
    pub label: Option<String>,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
/// Operator-facing OIDC broker snapshot; secret material is never included.
#[doc(hidden)]
pub struct OidcConfigResponse {
    /// Whether the broker accepts new authorize starts.
    #[schema(example = true)]
    enabled: bool,
    /// Broker-wide email domain allowlist applied before per-provider rules.
    #[schema(example = json!(["example.com"]))]
    allowed_email_domains: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    /// Configured `integrations.public_origin` (issuer / callback / invite base).
    #[schema(example = "https://books.example.com")]
    public_origin: Option<String>,
    /// Effective issuer origin (`public_origin`, else this request, else localhost).
    #[schema(example = "https://books.example.com")]
    issuer_url: String,
    /// Origin detected from this request (loopback IPs rewritten to `localhost`).
    #[schema(example = "http://localhost:8787")]
    detected_origin: String,
    /// Absolute OpenID discovery URL (`/.well-known/openid-configuration`).
    #[schema(example = "https://books.example.com/.well-known/openid-configuration")]
    discovery_url: String,
    /// Absolute authorization endpoint (`/oidc/authorize`) for Bookclerk-as-IdP.
    #[schema(example = "https://books.example.com/oidc/authorize")]
    authorization_endpoint: String,
    /// Absolute token endpoint (`/oidc/token`) for Bookclerk-as-IdP.
    #[schema(example = "https://books.example.com/oidc/token")]
    token_endpoint: String,
    /// Absolute userinfo endpoint (`/oidc/userinfo`) for Bookclerk-as-IdP.
    #[schema(example = "https://books.example.com/oidc/userinfo")]
    userinfo_endpoint: String,
    /// Absolute revocation endpoint (`/oidc/revoke`) for Bookclerk-as-IdP.
    #[schema(example = "https://books.example.com/oidc/revoke")]
    revocation_endpoint: String,
    /// Absolute `/api/auth/oidc/callback` a sign-in started from this address
    /// returns to: on the issuer origin, or on the loopback address the
    /// browser is on.
    #[schema(example = "https://books.example.com/api/auth/oidc/callback")]
    callback_url: String,
    /// Configured IdPs with presence flags instead of secret material.
    providers: Vec<OidcProviderView>,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
/// One IdP as shown to an operator (no client secret or Apple PEM).
struct OidcProviderView {
    /// Stable provider id used in authorize URLs and sealed-row names.
    #[schema(example = "google")]
    id: String,
    /// Operator-facing display name.
    #[schema(example = "Google")]
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    /// Built-in social preset (`google`, `github`, `apple`, `discord`) when not a generic issuer.
    #[schema(example = "google")]
    preset: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    /// OpenID issuer URL for discovery when no social preset applies.
    #[schema(example = "https://accounts.google.com")]
    issuer: Option<String>,
    /// OAuth client id registered at the IdP.
    #[schema(example = "123456789012-a1b2c3d4e5f6g7h8i9j0k1l2m3n4o5p6.apps.googleusercontent.com")]
    client_id: String,
    /// OAuth scopes requested at authorize.
    #[schema(example = json!(["openid", "profile", "email"]))]
    scopes: Vec<String>,
    /// How a first login becomes a portal user (JIT, mapped role, allowlist, invite-only).
    #[schema(value_type = String)]
    #[schema(example = "allowlist")]
    provision: OidcProvisionMode,
    /// Portal role used when no mapped claim matches (`member` by default).
    #[schema(example = "member")]
    default_role: String,
    /// Claim name read from id_token/userinfo for role mapping (`groups` by default).
    #[schema(example = "groups")]
    role_claim: String,
    /// IdP group/role claim values mapped onto Bookclerk portal roles.
    #[schema(example = json!({}))]
    role_map: BTreeMap<String, String>,
    /// When true, a verified email may attach this IdP to an existing user.
    #[schema(example = true)]
    link_by_email: bool,
    /// Per-provider email domain allowlist (in addition to the broker-wide list).
    #[schema(example = json!(["example.com"]))]
    allowed_email_domains: Vec<String>,
    /// Exact emails permitted under allowlist provision.
    #[schema(example = json!(["dana@example.com"]))]
    allowed_emails: Vec<String>,
    /// Exact IdP subject ids permitted under allowlist provision.
    #[schema(example = json!(["248289761001"]))]
    allowed_subjects: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    /// Apple Developer team id used to mint the client-secret JWT.
    #[schema(example = "A1B2C3D4E5")]
    apple_team_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    /// Apple Sign In key id paired with the sealed private key.
    #[schema(example = "K9L8M7N6P5")]
    apple_key_id: Option<String>,
    /// Whether a client secret exists in env, TOML, or the sealed store (value never returned).
    #[schema(example = true)]
    has_client_secret: bool,
    /// Whether an Apple PEM exists in env, TOML, or the sealed store (PEM never returned).
    #[schema(example = false)]
    has_apple_private_key: bool,
    /// Where the client secret was found: `env`, `config`, `store`, or `none`.
    #[schema(example = "store")]
    secret_source: &'static str,
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
/// Operator PUT body that replaces the broker table (secrets omitted or replaced).
#[doc(hidden)]
pub struct OidcConfigPut {
    /// Whether the broker should accept authorize starts after this write.
    #[schema(example = true)]
    pub enabled: bool,
    #[serde(default)]
    /// Replacement broker-wide email domain allowlist.
    #[schema(example = json!(["example.com"]))]
    pub allowed_email_domains: Vec<String>,
    #[serde(default, deserialize_with = "deserialize_bounded_oidc_providers")]
    /// Full replacement list of IdPs (omitted secrets keep the previous generation).
    pub providers: Vec<OidcProviderPut>,
    /// `integrations.public_origin`. Omit to leave unchanged; empty string clears.
    #[serde(default)]
    #[schema(example = "https://books.example.com")]
    pub public_origin: Option<String>,
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
/// One IdP in a PUT: omit secret fields to keep, empty string to clear.
#[doc(hidden)]
pub struct OidcProviderPut {
    /// Stable provider id; also the logical name of the sealed client-secret row.
    #[schema(example = "google")]
    pub id: String,
    #[serde(default)]
    /// Operator-facing display name stored in config.toml.
    #[schema(example = "Google")]
    pub name: String,
    #[serde(default)]
    /// Built-in social preset; empty or omitted means a generic OpenID issuer.
    #[schema(example = "google")]
    pub preset: Option<String>,
    #[serde(default)]
    /// OpenID issuer URL required when `preset` is unset.
    #[schema(example = "https://accounts.google.com")]
    pub issuer: Option<String>,
    /// OAuth client id registered at the IdP.
    #[schema(example = "123456789012-a1b2c3d4e5f6g7h8i9j0k1l2m3n4o5p6.apps.googleusercontent.com")]
    pub client_id: String,
    /// Omit to keep; empty string to clear; non-empty to store.
    #[serde(default)]
    #[schema(example = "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4b5c")]
    pub client_secret: Option<String>,
    #[serde(default)]
    /// OAuth scopes; empty is replaced with the provider default set.
    #[schema(example = json!(["openid", "profile", "email"]))]
    pub scopes: Vec<String>,
    #[serde(default)]
    /// JIT, mapped-role, allowlist, or invite-only policy for first login.
    #[schema(value_type = String)]
    #[schema(example = "allowlist")]
    pub provision: OidcProvisionMode,
    #[serde(default = "default_member_role")]
    /// Fallback portal role when no mapped claim matches.
    #[schema(example = "member")]
    pub default_role: String,
    #[serde(default = "default_groups_claim")]
    /// Claim name used for role mapping (defaults to `groups`).
    #[schema(example = "groups")]
    pub role_claim: String,
    #[serde(default)]
    /// Claim value to portal role mapping applied at provision time.
    #[schema(example = json!({}))]
    pub role_map: BTreeMap<String, String>,
    #[serde(default)]
    /// When true, verified email may attach this IdP to an existing user.
    #[schema(example = true)]
    pub link_by_email: bool,
    #[serde(default)]
    /// Per-provider email domain allowlist.
    #[schema(example = json!(["example.com"]))]
    pub allowed_email_domains: Vec<String>,
    #[serde(default)]
    /// Exact emails permitted under allowlist provision.
    #[schema(example = json!(["dana@example.com"]))]
    pub allowed_emails: Vec<String>,
    #[serde(default)]
    /// Exact IdP subject ids permitted under allowlist provision.
    #[schema(example = json!(["248289761001"]))]
    pub allowed_subjects: Vec<String>,
    #[serde(default)]
    /// Apple Developer team id for client-secret JWT minting.
    #[schema(example = "A1B2C3D4E5")]
    pub apple_team_id: Option<String>,
    #[serde(default)]
    /// Apple Sign In key id paired with the sealed private key.
    #[schema(example = "K9L8M7N6P5")]
    pub apple_key_id: Option<String>,
    /// Omit to keep; empty string to clear; non-empty to store.
    #[serde(default)]
    #[schema(
        example = "-----BEGIN PRIVATE KEY-----\nMIGTAgEAMBMGByqGSM49AgEG…\n-----END PRIVATE KEY-----"
    )]
    pub apple_private_key: Option<String>,
}

/// Default portal role when a PUT omits `default_role`.
fn default_member_role() -> String {
    "member".into()
}

/// Default role-claim name (`groups`) when a PUT omits `role_claim`.
fn default_groups_claim() -> String {
    "groups".into()
}

/// JSON error body for operator config mutations (`error: oidc_config`).
#[doc(hidden)]
pub fn oidc_config_error(status: StatusCode, message: impl Into<String>) -> Response {
    (
        status,
        Json(crate::http_error::ErrorJson::new(
            status,
            "oidc_config",
            message.into(),
        )),
    )
        .into_response()
}

/// Builds `{origin}/api/auth/oidc/callback` from the origin a sign-in returns to.
#[doc(hidden)]
pub fn oidc_callback_url(origin: &str) -> String {
    format!("{origin}/api/auth/oidc/callback")
}

/// Parse Settings / PUT `public_origin`: empty clears; otherwise an http(s) origin.
///
/// # Errors
///
/// Returns a message saying why the step failed.
#[doc(hidden)]
pub fn parse_public_origin_input(raw: &str) -> Result<Option<String>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let parsed = url::Url::parse(trimmed).map_err(|_| {
        "public origin must be an absolute http(s) URL such as https://bookclerk.example.com"
            .to_string()
    })?;
    if parsed.scheme() != "http" && parsed.scheme() != "https" {
        return Err("public origin must use http or https".into());
    }
    if parsed.host_str().is_none() {
        return Err("public origin must include a host".into());
    }
    if parsed.path() != "/" && !parsed.path().is_empty() {
        return Err("public origin must not include a path".into());
    }
    if parsed.query().is_some() || parsed.fragment().is_some() {
        return Err("public origin must not include a query or fragment".into());
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("public origin must not include credentials".into());
    }
    Ok(Some(crate::origin::rewrite_loopback_host(
        &parsed.origin().ascii_serialization(),
    )))
}

/// True when the provider's `BOOKCLERK_OIDC_*` env var is a non-empty secret.
#[doc(hidden)]
pub fn env_has_client_secret(provider_id: &str) -> bool {
    bookclerk_config::secret_var(&oidc_client_secret_env_key(provider_id))
        .is_some_and(|v| !v.trim().is_empty())
}

/// True when config.toml still embeds a non-empty client secret (legacy).
#[doc(hidden)]
pub fn toml_has_client_secret(provider: &OidcProviderConfig) -> bool {
    provider
        .client_secret
        .as_deref()
        .map(str::trim)
        .is_some_and(|s| !s.is_empty())
}

/// Current secret-generation counter used to name sealed OIDC rows.
#[doc(hidden)]
pub async fn live_oidc_generation(state: &AppState) -> u64 {
    state.config.read().await.auth.oidc.secret_generation
}

/// True when a sealed `oidc_client` row exists for this provider generation.
#[doc(hidden)]
pub async fn store_has_client_secret(state: &AppState, provider_id: &str) -> bool {
    let generation = live_oidc_generation(state).await;
    let library = state.library_snapshot().await;
    let store = SecretStore::new(library.db());
    store
        .get(
            secret_kind::OIDC_CLIENT,
            Some("oidc"),
            secret_account_type::OPERATOR,
            Some("operator"),
            &oidc_secret_store_name(provider_id, generation),
        )
        .await
        .ok()
        .flatten()
        .is_some()
}

/// Reports where a client secret can be read: env, TOML, sealed store, or none.
#[doc(hidden)]
pub async fn secret_source_for(state: &AppState, provider: &OidcProviderConfig) -> &'static str {
    if env_has_client_secret(&provider.id) {
        return "env";
    }
    if toml_has_client_secret(provider) {
        return "config";
    }
    if store_has_client_secret(state, &provider.id).await {
        return "store";
    }
    "none"
}

/// Trims and drops empty strings from allowlist and scope vectors.
#[doc(hidden)]
pub fn trim_list(values: Vec<String>) -> Vec<String> {
    values
        .into_iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

/// Maps a PUT provider into config, leaving secrets unset so they stay sealed.
#[doc(hidden)]
pub fn provider_from_put(p: OidcProviderPut) -> OidcProviderConfig {
    let mut cfg = OidcProviderConfig {
        id: p.id.trim().to_string(),
        name: p.name.trim().to_string(),
        preset: p
            .preset
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty()),
        issuer: p
            .issuer
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty()),
        client_id: p.client_id.trim().to_string(),
        client_secret: None,
        scopes: trim_list(p.scopes),
        provision: p.provision,
        default_role: p.default_role.trim().to_string(),
        role_claim: p.role_claim.trim().to_string(),
        role_map: p.role_map,
        link_by_email: p.link_by_email,
        apple_team_id: p
            .apple_team_id
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty()),
        apple_key_id: p
            .apple_key_id
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty()),
        apple_private_key: None,
        allowed_email_domains: trim_list(p.allowed_email_domains),
        allowed_emails: trim_list(p.allowed_emails),
        allowed_subjects: trim_list(p.allowed_subjects),
    };
    if cfg.scopes.is_empty() {
        cfg.scopes = OidcProviderConfig::default().scopes;
    }
    if cfg.default_role.is_empty() {
        cfg.default_role = default_member_role();
    }
    if cfg.role_claim.is_empty() {
        cfg.role_claim = default_groups_claim();
    }
    cfg
}

/// Logical secret name for the Apple PEM (`{provider_id}__apple_key`).
#[doc(hidden)]
pub fn apple_key_secret_name(provider_id: &str) -> String {
    format!("{}__apple_key", provider_id.trim())
}

/// True when the provider's Apple PEM env var is non-empty.
#[doc(hidden)]
pub fn env_has_apple_private_key(provider_id: &str) -> bool {
    bookclerk_config::secret_var(&oidc_apple_private_key_env_key(provider_id))
        .is_some_and(|v| !v.trim().is_empty())
}

/// True when config.toml still embeds a non-empty Apple PEM (legacy).
#[doc(hidden)]
pub fn toml_has_apple_private_key(provider: &OidcProviderConfig) -> bool {
    provider
        .apple_private_key
        .as_deref()
        .map(str::trim)
        .is_some_and(|s| !s.is_empty())
}

/// True when a sealed Apple PEM row exists for this provider generation.
#[doc(hidden)]
pub async fn store_has_apple_private_key(state: &AppState, provider_id: &str) -> bool {
    let generation = live_oidc_generation(state).await;
    let library = state.library_snapshot().await;
    let store = SecretStore::new(library.db());
    store
        .get(
            secret_kind::OIDC_CLIENT,
            Some("oidc"),
            secret_account_type::OPERATOR,
            Some("operator"),
            &oidc_secret_store_name(&apple_key_secret_name(provider_id), generation),
        )
        .await
        .ok()
        .flatten()
        .is_some()
}

/// Test failpoint: `-1` unlimited; `0` fail next mutation; `n>0` succeed `n` times then fail.
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub static SECRET_MUTATION_SUCCESSES_REMAINING: std::sync::atomic::AtomicI32 =
    std::sync::atomic::AtomicI32::new(-1);

/// Test failpoint for the config.toml publish step (after next-generation secrets exist).
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub static CONFIG_WRITE_SUCCESSES_REMAINING: std::sync::atomic::AtomicI32 =
    std::sync::atomic::AtomicI32::new(-1);

/// Test-only: fail the next sealed-secret write after N successes (`-1` = off).
///
/// # Errors
///
/// Returns a message saying why the step failed.
#[doc(hidden)]
pub fn oidc_secret_mutation_failpoint() -> Result<(), String> {
    #[cfg(any(test, feature = "test-support"))]
    {
        use std::sync::atomic::Ordering;
        let remaining = SECRET_MUTATION_SUCCESSES_REMAINING.load(Ordering::SeqCst);
        if remaining == 0 {
            return Err("injected oidc secret mutation failure".into());
        }
        if remaining > 0 {
            SECRET_MUTATION_SUCCESSES_REMAINING.fetch_sub(1, Ordering::SeqCst);
        }
    }
    Ok(())
}

/// Test-only: fail the config.toml publish after N successes (`-1` = off).
///
/// # Errors
///
/// Returns a message saying why the step failed.
#[doc(hidden)]
pub fn oidc_config_write_failpoint() -> Result<(), String> {
    #[cfg(any(test, feature = "test-support"))]
    {
        use std::sync::atomic::Ordering;
        let remaining = CONFIG_WRITE_SUCCESSES_REMAINING.load(Ordering::SeqCst);
        if remaining == 0 {
            return Err("injected oidc config write failure".into());
        }
        if remaining > 0 {
            CONFIG_WRITE_SUCCESSES_REMAINING.fetch_sub(1, Ordering::SeqCst);
        }
    }
    Ok(())
}

/// Loads one operator `oidc_client` row by sealed-store name; fail-closed on DB error.
///
/// # Errors
///
/// Returns a message saying why the step failed.
#[doc(hidden)]
pub async fn load_oidc_secret_row(
    state: &AppState,
    name: &str,
) -> Result<Option<EncryptedSecretRecord>, String> {
    let library = state.library_snapshot().await;
    SecretStore::new(library.db())
        .get(
            secret_kind::OIDC_CLIENT,
            Some("oidc"),
            secret_account_type::OPERATOR,
            Some("operator"),
            name.trim(),
        )
        .await
        .map_err(|e| format!("could not load secret snapshot: {e}"))
}

/// Seals a stored OIDC secret again under its next generation name.
///
/// A sealed value opens only under the name it was sealed for, so the old
/// ciphertext can't be copied. An unreadable one stops the save.
///
/// # Errors
///
/// Returns a message saying why the step failed.
#[doc(hidden)]
pub async fn copy_oidc_secret_row(
    state: &AppState,
    from_name: &str,
    to_name: &str,
) -> Result<(), String> {
    if from_name == to_name {
        return Ok(());
    }
    let Some(row) = load_oidc_secret_row(state, from_name).await? else {
        return Ok(());
    };
    let plaintext = zeroize::Zeroizing::new(
        bookclerk_library::unseal_secret(&row)
            .map_err(|e| format!("could not copy secret: {e}"))?,
    );
    let row = build_sealed_record(
        &plaintext,
        secret_kind::OIDC_CLIENT,
        "oidc",
        secret_account_type::OPERATOR,
        "operator",
        to_name,
    )
    .map_err(|e| format!("could not seal secret: {e}"))?;
    let library = state.library_snapshot().await;
    SecretStore::new(library.db())
        .upsert(&row)
        .await
        .map_err(|e| format!("could not copy secret: {e}"))
}

/// Seals plaintext with the process DEK and upserts an operator `oidc_client` row.
///
/// # Errors
///
/// Returns a message saying why the step failed.
#[doc(hidden)]
pub async fn persist_oidc_secret_named(
    state: &AppState,
    name: &str,
    plaintext: &str,
) -> Result<(), String> {
    oidc_secret_mutation_failpoint()?;
    let record = build_sealed_record(
        plaintext.as_bytes(),
        secret_kind::OIDC_CLIENT,
        "oidc",
        secret_account_type::OPERATOR,
        "operator",
        name.trim(),
    )
    .map_err(|e| format!("could not seal secret: {e}"))?;
    let library = state.library_snapshot().await;
    SecretStore::new(library.db())
        .upsert(&record)
        .await
        .map_err(|e| format!("could not store secret: {e}"))?;
    bookclerk_config::register_secret(plaintext);
    Ok(())
}

/// Seals a client secret under the generation-qualified provider name.
///
/// # Errors
///
/// Returns a message saying why the step failed.
#[doc(hidden)]
pub async fn persist_oidc_secret(
    state: &AppState,
    provider_id: &str,
    plaintext: &str,
    generation: u64,
) -> Result<(), String> {
    persist_oidc_secret_named(
        state,
        &oidc_secret_store_name(provider_id, generation),
        plaintext,
    )
    .await
}

/// Seals an Apple PEM under the generation-qualified `{id}__apple_key` name.
///
/// # Errors
///
/// Returns a message saying why the step failed.
#[doc(hidden)]
pub async fn persist_apple_private_key(
    state: &AppState,
    provider_id: &str,
    plaintext: &str,
    generation: u64,
) -> Result<(), String> {
    persist_oidc_secret_named(
        state,
        &oidc_secret_store_name(&apple_key_secret_name(provider_id), generation),
        plaintext,
    )
    .await
}

/// Deletes one operator `oidc_client` row by name (used on generation rollback).
///
/// # Errors
///
/// Returns a message saying why the step failed.
#[doc(hidden)]
pub async fn delete_named_oidc_secret(state: &AppState, name: &str) -> Result<(), String> {
    let library = state.library_snapshot().await;
    SecretStore::new(library.db())
        .delete(
            secret_kind::OIDC_CLIENT,
            Some("oidc"),
            secret_account_type::OPERATOR,
            Some("operator"),
            name.trim(),
        )
        .await
        .map_err(|e| format!("could not delete secret: {e}"))
}

/// Operator GET: broker settings plus secret-presence flags (never plaintext).
#[utoipa::path(
    get,
    path = "/api/auth/oidc/config",
    responses(
        (status = 200, description = "Broker settings, with secrets as presence flags.", body = OidcConfigResponse),
        (status = 401, description = "The caller is not signed in."),
        (status = 403, description = "The caller is neither the operator nor an Owner (`forbidden`), or must enroll a second factor first (`mfa_enrollment_required`).", body = crate::http_error::ErrorJson, examples(
            ("forbidden" = (summary = "The caller is neither the operator nor an Owner.", value = json!({"error": "forbidden", "message": "You do not have access to this resource.", "status": 403}))),
            ("mfa_enrollment_required" = (summary = "The Owner must enroll a second factor first.", value = json!({"error": "mfa_enrollment_required", "message": "This server requires a passkey or authenticator app. Set one up to continue, or log out and finish later.", "status": 403}))),
        )),
    ),
)]
#[doc(hidden)]
pub async fn get_oidc_config(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Json<OidcConfigResponse> {
    let cfg = state.config.read().await;
    let enabled = cfg.auth.oidc.enabled;
    let allowed_email_domains = cfg.auth.oidc.allowed_email_domains.clone();
    let public_origin =
        crate::origin::configured_public_origin(cfg.integrations.effective_public_origin())
            .map(|o| crate::origin::rewrite_loopback_host(&o));
    let configured = cfg.auth.oidc.providers.clone();
    let detected_origin = crate::origin::detected_origin(&headers, &cfg.daemon.listen);
    let issuer_url = crate::origin::effective_origin_from_config(&cfg, Some(&headers));
    let return_origin = crate::origin::sign_in_return_origin(&cfg, Some(&headers));
    drop(cfg);
    let mut providers = Vec::with_capacity(configured.len());
    for provider in &configured {
        let source = secret_source_for(&state, provider).await;
        providers.push(OidcProviderView {
            id: provider.id.clone(),
            name: provider.name.clone(),
            preset: provider.preset.clone(),
            issuer: provider.issuer.clone(),
            client_id: provider.client_id.clone(),
            scopes: provider.scopes.clone(),
            provision: provider.provision,
            default_role: provider.default_role.clone(),
            role_claim: provider.role_claim.clone(),
            role_map: provider.role_map.clone(),
            link_by_email: provider.link_by_email,
            allowed_email_domains: provider.allowed_email_domains.clone(),
            allowed_emails: provider.allowed_emails.clone(),
            allowed_subjects: provider.allowed_subjects.clone(),
            apple_team_id: provider.apple_team_id.clone(),
            apple_key_id: provider.apple_key_id.clone(),
            has_client_secret: source != "none",
            has_apple_private_key: env_has_apple_private_key(&provider.id)
                || toml_has_apple_private_key(provider)
                || store_has_apple_private_key(&state, &provider.id).await,
            secret_source: source,
        });
    }
    Json(OidcConfigResponse {
        enabled,
        allowed_email_domains,
        public_origin: public_origin.clone(),
        issuer_url: issuer_url.clone(),
        detected_origin,
        discovery_url: format!("{issuer_url}/.well-known/openid-configuration"),
        authorization_endpoint: format!("{issuer_url}/oidc/authorize"),
        token_endpoint: format!("{issuer_url}/oidc/token"),
        userinfo_endpoint: format!("{issuer_url}/oidc/userinfo"),
        revocation_endpoint: format!("{issuer_url}/oidc/revoke"),
        callback_url: oidc_callback_url(&return_origin),
        providers,
    })
}

/// Operator-only PUT: writes next-generation sealed secrets, then publishes config.toml.
#[utoipa::path(
    put,
    path = "/api/auth/oidc/config",
    request_body = OidcConfigPut,
    responses(
        (status = 200, description = "The settings after the change.", body = OidcConfigResponse),
        (status = 400, description = "A provider or the public origin is invalid (`oidc_config`).", body = crate::http_error::ErrorJson, example = json!({"error": "oidc_config", "message": "public origin must use http or https", "status": 400})),
        (status = 500, description = "The configuration file or the sealed secrets could not be written (`oidc_config`).", body = crate::http_error::ErrorJson, example = json!({"error": "oidc_config", "message": "failed to write config.toml: Permission denied (os error 13)", "status": 500})),
    ),
)]
#[doc(hidden)]
#[allow(clippy::missing_errors_doc)] // Its doc comment is the route's OpenAPI description.
pub async fn put_oidc_config(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<OidcConfigPut>,
) -> Result<Json<OidcConfigResponse>, Response> {
    let _reload_guard = state.reload_lock.lock().await;

    let config_path = {
        let cfg = state.config.read().await;
        cfg.paths.as_ref().map(|p| p.config_file.clone())
    };
    let Some(config_path) = config_path else {
        return Err(oidc_config_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "config path is not available",
        ));
    };

    let old_providers = {
        let cfg = state.config.read().await;
        cfg.auth.oidc.providers.clone()
    };
    let old_gen = {
        let cfg = state.config.read().await;
        cfg.auth.oidc.secret_generation
    };
    let old_by_id: BTreeMap<String, OidcProviderConfig> = old_providers
        .iter()
        .map(|p| (p.id.trim().to_string(), p.clone()))
        .collect();
    let next_gen = old_gen.saturating_add(1);
    let next_public_origin = match body.public_origin.as_deref() {
        None => None,
        Some(raw) => match parse_public_origin_input(raw) {
            Ok(origin) => Some(origin),
            Err(msg) => return Err(oidc_config_error(StatusCode::BAD_REQUEST, msg)),
        },
    };

    if body.providers.len() > MAX_OIDC_PROVIDERS {
        return Err(oidc_config_error(
            StatusCode::BAD_REQUEST,
            format!("at most {MAX_OIDC_PROVIDERS} identity providers"),
        ));
    }

    let mut next = OidcBrokerConfig {
        enabled: body.enabled,
        allowed_email_domains: trim_list(body.allowed_email_domains),
        providers: Vec::with_capacity(MAX_OIDC_PROVIDERS),
        secret_generation: next_gen,
    };
    let mut secret_actions: Vec<(String, Option<String>, bool)> = Vec::new();
    let mut apple_key_actions: Vec<(String, Option<String>, bool)> = Vec::new();

    for put in body.providers {
        let secret_action = put.client_secret.clone();
        let apple_key_action = put.apple_private_key.clone();
        let mut provider = provider_from_put(put);
        let id = provider.id.clone();
        match secret_action.as_deref().map(str::trim) {
            Some(secret) if !secret.is_empty() => {
                secret_actions.push((id.clone(), Some(secret.to_string()), false));
                provider.client_secret = None;
            }
            Some(_) => {
                secret_actions.push((id.clone(), None, true));
                provider.client_secret = None;
            }
            None => {
                if let Some(old) = old_by_id.get(&provider.id) {
                    if toml_has_client_secret(old) {
                        provider.client_secret = old.client_secret.clone();
                    }
                }
            }
        }
        match apple_key_action.as_deref().map(str::trim) {
            Some(key) if !key.is_empty() => {
                apple_key_actions.push((id, Some(key.to_string()), false));
                provider.apple_private_key = None;
            }
            Some(_) => {
                apple_key_actions.push((id, None, true));
                provider.apple_private_key = None;
            }
            None => {
                if let Some(old) = old_by_id.get(&provider.id) {
                    if toml_has_apple_private_key(old) {
                        provider.apple_private_key = old.apple_private_key.clone();
                    }
                }
            }
        }
        next.providers.push(provider);
    }

    if let Err(err) = next.validate_providers() {
        return Err(oidc_config_error(StatusCode::BAD_REQUEST, err.to_string()));
    }

    let mut next_logical = BTreeSet::new();
    for provider in &next.providers {
        next_logical.insert(provider.id.trim().to_string());
        next_logical.insert(apple_key_secret_name(&provider.id));
    }
    let mut old_logical = BTreeSet::new();
    for old in &old_providers {
        old_logical.insert(old.id.trim().to_string());
        old_logical.insert(apple_key_secret_name(&old.id));
    }
    let next_names: Vec<String> = next_logical
        .iter()
        .map(|logical| oidc_secret_store_name(logical, next_gen))
        .collect();
    let mut written = BTreeSet::new();
    let mut cleared = BTreeSet::new();

    let apply = async {
        for provider in &mut next.providers {
            if let Some(secret) = provider
                .client_secret
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
            {
                persist_oidc_secret(&state, &provider.id, &secret, next_gen).await?;
                written.insert(provider.id.trim().to_string());
                provider.client_secret = None;
            }
            if let Some(key) = provider
                .apple_private_key
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
            {
                persist_apple_private_key(&state, &provider.id, &key, next_gen).await?;
                written.insert(apple_key_secret_name(&provider.id));
                provider.apple_private_key = None;
            }
        }
        for (id, secret, clear) in &secret_actions {
            if let Some(secret) = secret {
                persist_oidc_secret(&state, id, secret, next_gen).await?;
                written.insert(id.clone());
            } else if *clear {
                cleared.insert(id.clone());
            }
        }
        for (id, key, clear) in &apple_key_actions {
            let logical = apple_key_secret_name(id);
            if let Some(key) = key {
                persist_apple_private_key(&state, id, key, next_gen).await?;
                written.insert(logical);
            } else if *clear {
                cleared.insert(logical);
            }
        }
        for logical in &next_logical {
            if written.contains(logical) || cleared.contains(logical) {
                continue;
            }
            copy_oidc_secret_row(
                &state,
                &oidc_secret_store_name(logical, old_gen),
                &oidc_secret_store_name(logical, next_gen),
            )
            .await?;
        }
        oidc_config_write_failpoint()?;
        {
            let mut staged = state.config.read().await.clone();
            staged.auth.oidc = next.clone();
            if let Some(origin) = next_public_origin.clone() {
                staged.integrations.public_origin = origin;
            }
            staged.register_known_secrets();
            staged
                .write_toml_file(&config_path)
                .map_err(|err| format!("failed to write config.toml: {err}"))?;
        }
        {
            let mut cfg = state.config.write().await;
            cfg.auth.oidc = next.clone();
            if let Some(origin) = next_public_origin.clone() {
                cfg.integrations.public_origin = origin;
            }
            cfg.register_known_secrets();
        }
        for logical in old_logical.union(&next_logical) {
            let old_name = oidc_secret_store_name(logical, old_gen);
            let new_name = oidc_secret_store_name(logical, next_gen);
            if old_name != new_name {
                if let Err(err) = delete_named_oidc_secret(&state, &old_name).await {
                    tracing::error!(
                        secret = %old_name,
                        error = %err,
                        "failed to drop previous OIDC secret generation"
                    );
                }
            }
        }
        Ok::<(), String>(())
    }
    .await;

    if let Err(err) = apply {
        let mut rollback_errs = Vec::new();
        for name in &next_names {
            if let Err(restore_err) = delete_named_oidc_secret(&state, name).await {
                rollback_errs.push(restore_err);
            }
        }
        let message = if rollback_errs.is_empty() {
            err
        } else {
            format!(
                "{err}; also failed to drop unpublished secret generation: {}",
                rollback_errs.join("; ")
            )
        };
        return Err(oidc_config_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            message,
        ));
    }

    Ok(get_oidc_config(State(state.clone()), headers).await)
}

/// Lists OIDC portal identities for the cookie-authenticated caller.
#[utoipa::path(
    get,
    path = "/api/auth/oidc/identities",
    security(("portalSession" = [])),
    responses(
        (status = 200, description = "The caller's linked identities.", body = LinkedIdentitiesResponse),
        (status = 401, description = "The caller is not signed in, or has no first-party user."),
        (status = 500, description = "The identities could not be read."),
        (status = 503, description = "The sign-in could not be checked because the library did not answer in time (`session_check_unavailable`); ask again after `Retry-After` seconds."),
    ),
)]
#[doc(hidden)]
#[allow(clippy::missing_errors_doc)] // Its doc comment is the route's OpenAPI description.
pub async fn list_identities(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<LinkedIdentitiesResponse>, CallerRefusal> {
    let library = state.library_snapshot().await;
    let identity = require_portal_identity(&library, &headers).await?;
    let (_, _, user, _) = resolve_portal_caller_identity(&library, &identity).await?;
    let user = user.ok_or(StatusCode::UNAUTHORIZED)?;
    let rows = library
        .list_portal_identities_for_user(user.id)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let identities = rows
        .into_iter()
        .map(|p| LinkedIdentity {
            provider: p.provider,
            external_user_id: p.external_user_id,
            label: p.label,
        })
        .collect();
    Ok(Json(LinkedIdentitiesResponse { identities }))
}

/// Starts an OIDC login authorize redirect, honoring login throttle.
#[utoipa::path(
    get,
    path = "/api/auth/oidc/login",
    params(ProviderQuery),
    responses(
        (status = 307, description = "Redirects to the identity provider, with the transaction cookie set."),
        (status = 400, description = "No provider was named. Browsers get an HTML page; a request that asks for JSON (`Accept` or `Content-Type`) gets the standard error body.", content(
            (crate::http_error::ErrorJson = "application/json"),
            (String = "text/html"),
        )),
        (status = 404, description = "OIDC sign-in is disabled, or no enabled provider has this id. Browsers get an HTML page; a request that asks for JSON (`Accept` or `Content-Type`) gets the standard error body.", content(
            (crate::http_error::ErrorJson = "application/json"),
            (String = "text/html"),
        )),
        (status = 429, description = "Too many attempts; retry after `Retry-After` seconds. Browsers get an HTML page; a request that asks for JSON (`Accept` or `Content-Type`) gets the standard error body.", headers(("Retry-After" = u64, description = "Seconds to wait before retrying.")), content(
            (crate::http_error::ErrorJson = "application/json"),
            (String = "text/html"),
        )),
        (status = 500, description = "The transaction could not be stored. Browsers get an HTML page; a request that asks for JSON (`Accept` or `Content-Type`) gets the standard error body.", content(
            (crate::http_error::ErrorJson = "application/json"),
            (String = "text/html"),
        )),
        (status = 502, description = "The provider's discovery document could not be fetched. Browsers get an HTML page; a request that asks for JSON (`Accept` or `Content-Type`) gets the standard error body.", content(
            (crate::http_error::ErrorJson = "application/json"),
            (String = "text/html"),
        )),
    ),
)]
#[doc(hidden)]
#[allow(clippy::missing_errors_doc)] // Its doc comment is the route's OpenAPI description.
pub async fn login_start(
    State(state): State<Arc<AppState>>,
    ClientIp(client_key): ClientIp,
    headers: HeaderMap,
    Query(q): Query<ProviderQuery>,
) -> Result<Response, StatusCode> {
    let auth = state.auth_snapshot().await;
    if let Some(retry_after) = auth.login_throttle_check(&client_key).await {
        return Ok(too_many_requests(retry_after));
    }
    match start_authorize(&state, Some(&headers), q.provider.as_deref(), "login", None).await {
        // Starting a sign-in proves nothing, so the client's failures stay.
        Ok(res) => Ok(res),
        Err(StatusCode::INTERNAL_SERVER_ERROR) => {
            if let Some(retry_after) = auth.record_login_failure(&client_key).await {
                return Ok(too_many_requests(retry_after));
            }
            Err(StatusCode::INTERNAL_SERVER_ERROR)
        }
        Err(other) => {
            let _ = auth.record_login_failure(&client_key).await;
            Err(other)
        }
    }
}

/// Starts an Owner re-auth elevate flow against a linked IdP (`prompt=login`, `max_age=0`).
/// The callback elevates only when the ID token's `auth_time` shows a sign-in made for this request, give or take a minute.
#[utoipa::path(
    get,
    path = "/api/auth/oidc/elevate",
    params(ProviderQuery),
    security(("portalSession" = [])),
    responses(
        (status = 303, description = "The provider cannot say when a person signed in (GitHub, Discord): redirects to `/settings?sso_error=reauth`."),
        (status = 307, description = "Redirects to the identity provider for re-authentication, with the transaction cookie set."),
        (status = 400, description = "No provider was named and the Owner has no linked OIDC identity. Browsers get an HTML page; a request that asks for JSON (`Accept` or `Content-Type`) gets the standard error body.", content(
            (crate::http_error::ErrorJson = "application/json"),
            (String = "text/html"),
        )),
        (status = 401, description = "The caller is not signed in. Browsers get an HTML page; a request that asks for JSON (`Accept` or `Content-Type`) gets the standard error body.", content(
            (crate::http_error::ErrorJson = "application/json"),
            (String = "text/html"),
        )),
        (status = 403, description = "The caller is not an Owner. Browsers get an HTML page; a request that asks for JSON (`Accept` or `Content-Type`) gets the standard error body.", content(
            (crate::http_error::ErrorJson = "application/json"),
            (String = "text/html"),
        )),
        (status = 404, description = "OIDC sign-in is disabled, or no enabled provider has this id. Browsers get an HTML page; a request that asks for JSON (`Accept` or `Content-Type`) gets the standard error body.", content(
            (crate::http_error::ErrorJson = "application/json"),
            (String = "text/html"),
        )),
        (status = 429, description = "Too many attempts; retry after `Retry-After` seconds. Browsers get an HTML page; a request that asks for JSON (`Accept` or `Content-Type`) gets the standard error body.", headers(("Retry-After" = u64, description = "Seconds to wait before retrying.")), content(
            (crate::http_error::ErrorJson = "application/json"),
            (String = "text/html"),
        )),
        (status = 500, description = "The linked identities or the transaction could not be read or stored. Browsers get an HTML page; a request that asks for JSON (`Accept` or `Content-Type`) gets the standard error body.", content(
            (crate::http_error::ErrorJson = "application/json"),
            (String = "text/html"),
        )),
        (status = 502, description = "The provider's discovery document could not be fetched. Browsers get an HTML page; a request that asks for JSON (`Accept` or `Content-Type`) gets the standard error body.", content(
            (crate::http_error::ErrorJson = "application/json"),
            (String = "text/html"),
        )),
        (status = 503, description = "The sign-in could not be checked because the library did not answer in time (`session_check_unavailable`); ask again after `Retry-After` seconds. Browsers get an HTML page; a request that asks for JSON (`Accept` or `Content-Type`) gets the standard error body.", headers(("Retry-After" = u64, description = "Seconds to wait before asking again.")), content(
            (String = "text/html"),
        )),
    ),
)]
#[doc(hidden)]
#[allow(clippy::missing_errors_doc)] // Its doc comment is the route's OpenAPI description.
pub async fn elevate_start(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(q): Query<ProviderQuery>,
) -> Result<Response, CallerRefusal> {
    let library = state.library_snapshot().await;
    let caller = match require_portal_identity(&library, &headers).await {
        Ok(identity) => resolve_portal_caller_identity(&library, &identity).await,
        Err(refusal) => Err(refusal),
    };
    let (role, _, user, _) = match caller {
        Ok(caller) => caller,
        // A browser reaches this route by navigating, so it gets the
        // branded page (with `Retry-After`) rather than a JSON body.
        Err(CallerRefusal::SessionCheckUnavailable)
            if !crate::http_error::wants_json(&headers, "/api/auth/oidc/elevate") =>
        {
            let mut page = crate::http_error::document_error(
                StatusCode::SERVICE_UNAVAILABLE,
                crate::auth::SESSION_CHECK_UNAVAILABLE_MESSAGE,
            );
            page.headers_mut().insert(
                axum::http::header::RETRY_AFTER,
                axum::http::HeaderValue::from(crate::auth::SESSION_CHECK_RETRY_AFTER_SECS),
            );
            return Ok(page);
        }
        Err(refusal) => return Err(refusal),
    };
    if role != "owner" {
        return Err(StatusCode::FORBIDDEN.into());
    }
    let user = user.ok_or(StatusCode::FORBIDDEN)?;
    let named = q
        .provider
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let candidates: Vec<String> = match named {
        Some(id) => vec![id.to_string()],
        None => library
            .list_portal_identities_for_user(user.id)
            .await
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
            .into_iter()
            .filter_map(|p| p.provider.strip_prefix("oidc:").map(str::to_string))
            .collect(),
    };
    if candidates.is_empty() {
        return Err(StatusCode::BAD_REQUEST.into());
    }
    let provider_id = {
        let cfg = state.config.read().await;
        // A provider that is not configured is `start_authorize`'s to refuse.
        candidates.into_iter().find(|id| {
            cfg.auth
                .oidc
                .provider(id)
                .is_none_or(bookclerk_config::OidcProviderConfig::can_step_up)
        })
    };
    let Some(provider_id) = provider_id else {
        return Ok(sso_error_redirect(STEP_UP_NOT_FRESH));
    };
    Ok(start_authorize(
        &state,
        Some(&headers),
        Some(&provider_id),
        "elevate",
        Some(user.id),
    )
    .await?)
}

/// How long a sign-in at the provider may take, start to callback.
const RP_STATE_TTL: ChronoDuration = ChronoDuration::minutes(10);

/// Where an elevation goes when the provider did not show that the Owner
/// just signed in there. Settings then offers the password or a passkey.
const STEP_UP_NOT_FRESH: &str = "/settings?sso_error=reauth";

/// Persists hashed RP state and redirects to the IdP authorize URL with PKCE.
///
/// # Errors
///
/// Returns the HTTP status the route answers with when the caller is not allowed, the request is malformed or the store fails.
#[doc(hidden)]
pub async fn start_authorize(
    state: &AppState,
    headers: Option<&HeaderMap>,
    provider_id: Option<&str>,
    purpose: &str,
    user_id: Option<i64>,
) -> Result<Response, StatusCode> {
    let cfg = state.config.read().await;
    if !cfg.auth.oidc.enabled {
        return Err(StatusCode::NOT_FOUND);
    }
    let id = provider_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or(StatusCode::BAD_REQUEST)?;
    let provider = cfg
        .auth
        .oidc
        .provider(id)
        .cloned()
        .ok_or(StatusCode::NOT_FOUND)?;
    let origin = crate::origin::sign_in_return_origin(&cfg, headers);
    let tx_flags = oidc_transaction_cookie_flags(cfg.integrations.effective_public_origin());
    drop(cfg);
    let endpoints = resolve_endpoints(&provider)
        .await
        .map_err(|_| StatusCode::BAD_GATEWAY)?;
    let state_raw = Uuid::new_v4().to_string();
    let nonce = random_b64url(32);
    let verifier = random_b64url(32);
    let challenge = pkce_challenge(&verifier);
    let library = state.library_snapshot().await;
    library
        .insert_oidc_rp_state(
            &hash_token(&state_raw),
            provider.id.trim(),
            &verifier,
            &nonce,
            purpose,
            user_id,
            Utc::now() + RP_STATE_TTL,
        )
        .await
        .map_err(|err| {
            if err.to_string().contains("too many") {
                StatusCode::TOO_MANY_REQUESTS
            } else {
                StatusCode::INTERNAL_SERVER_ERROR
            }
        })?;
    let redirect_uri = oidc_callback_url(&origin);
    let mut url = format!(
        "{}?response_type=code&client_id={}&redirect_uri={}&state={}&scope={}&code_challenge={}&code_challenge_method=S256",
        endpoints.authorize,
        urlencoding(&provider.client_id),
        urlencoding(&redirect_uri),
        urlencoding(&state_raw),
        urlencoding(&provider.effective_scopes().join(" ")),
        urlencoding(&challenge),
    );
    if provider.effective_scopes().iter().any(|s| s == "openid") {
        url.push_str("&nonce=");
        url.push_str(&urlencoding(&nonce));
    }
    if purpose == "elevate" {
        url.push_str("&prompt=login&max_age=0");
        if provider.social_preset() == Some("google") {
            // Google leaves `auth_time` out unless it is asked for by name.
            url.push_str("&claims=");
            url.push_str(&urlencoding(
                r#"{"id_token":{"auth_time":{"essential":true}}}"#,
            ));
        }
    }
    if provider.social_preset() == Some("apple") {
        url.push_str("&response_mode=form_post");
    }
    let mut response = Redirect::temporary(&url).into_response();
    let cookie = format!("{OIDC_TX_COOKIE}={state_raw}; {tx_flags}; Max-Age=600");
    if let Ok(value) = header::HeaderValue::from_str(&cookie) {
        response.headers_mut().append(header::SET_COOKIE, value);
    }
    Ok(response)
}

#[derive(Debug, Deserialize, utoipa::IntoParams, utoipa::ToSchema)]
#[into_params(parameter_in = Query)]
/// Query or form_post fields from the IdP callback.
#[doc(hidden)]
pub struct CallbackParams {
    /// Authorization code to exchange; required unless `error` is set.
    #[schema(example = "4/0AX4XfWh3Q2x9kQ8y7Z6v5U4t3S2r1Q0p")]
    pub code: Option<String>,
    /// CSRF `state` that must match the `bookclerk_oidc_tx` cookie.
    #[schema(example = "c3RhdGUtOGY2ZTJkMWE")]
    pub state: Option<String>,
    /// IdP-reported deny/error; redirects the browser to `/?sso_error=denied`.
    #[schema(example = "access_denied")]
    pub error: Option<String>,
    /// Apple first-login name/email JSON (form_post only).
    #[schema(
        example = "{\"name\":{\"firstName\":\"Dana\",\"lastName\":\"Reader\"},\"email\":\"dana@example.com\"}"
    )]
    pub user: Option<String>,
}

/// GET callback (most IdPs); finishes the code exchange.
#[utoipa::path(
    get,
    path = "/api/auth/oidc/callback",
    params(CallbackParams),
    responses(
        (status = 303, description = "Redirects into the app: to `/` signed in, to `/settings` after an elevation, or with `sso_error` naming why sign-in did not finish (`denied`, `csrf`, `expired`, `nonce`, `sub`, `disabled`, `no_role`, `conflict`, `mismatch`, `reauth`)."),
        (status = 400, description = "The code or the state is missing, or an elevation has no user. Browsers get an HTML page; a request that asks for JSON (`Accept` or `Content-Type`) gets the standard error body.", content(
            (crate::http_error::ErrorJson = "application/json"),
            (String = "text/html"),
        )),
        (status = 403, description = "The elevated user is not an Owner. Browsers get an HTML page; a request that asks for JSON (`Accept` or `Content-Type`) gets the standard error body.", content(
            (crate::http_error::ErrorJson = "application/json"),
            (String = "text/html"),
        )),
        (status = 404, description = "OIDC sign-in is disabled, the provider is gone, or the elevated user no longer exists. Browsers get an HTML page; a request that asks for JSON (`Accept` or `Content-Type`) gets the standard error body.", content(
            (crate::http_error::ErrorJson = "application/json"),
            (String = "text/html"),
        )),
        (status = 500, description = "The transaction, the identities or the user could not be read or stored. Browsers get an HTML page; a request that asks for JSON (`Accept` or `Content-Type`) gets the standard error body.", content(
            (crate::http_error::ErrorJson = "application/json"),
            (String = "text/html"),
        )),
        (status = 502, description = "The provider's discovery, token, keys or userinfo endpoint failed, or its tokens were unusable. Browsers get an HTML page; a request that asks for JSON (`Accept` or `Content-Type`) gets the standard error body.", content(
            (crate::http_error::ErrorJson = "application/json"),
            (String = "text/html"),
        )),
    ),
)]
#[doc(hidden)]
#[allow(clippy::missing_errors_doc)] // Its doc comment is the route's OpenAPI description.
pub async fn callback_get(
    State(state): State<Arc<AppState>>,
    ClientIp(client): ClientIp,
    headers: HeaderMap,
    Query(q): Query<CallbackParams>,
) -> Result<Response, StatusCode> {
    finish_callback(&state, &client, &headers, q).await
}

/// POST callback (Apple `form_post`); finishes the code exchange.
#[utoipa::path(
    post,
    path = "/api/auth/oidc/callback",
    request_body(content = CallbackParams, content_type = "application/x-www-form-urlencoded"),
    responses(
        (status = 303, description = "Redirects into the app: to `/` signed in, to `/settings` after an elevation, or with `sso_error` naming why sign-in did not finish (`denied`, `csrf`, `expired`, `nonce`, `sub`, `disabled`, `no_role`, `conflict`, `mismatch`, `reauth`)."),
        (status = 400, description = "The code or the state is missing, or an elevation has no user. Browsers get an HTML page; a request that asks for JSON (`Accept` or `Content-Type`) gets the standard error body.", content(
            (crate::http_error::ErrorJson = "application/json"),
            (String = "text/html"),
        )),
        (status = 403, description = "The elevated user is not an Owner. Browsers get an HTML page; a request that asks for JSON (`Accept` or `Content-Type`) gets the standard error body.", content(
            (crate::http_error::ErrorJson = "application/json"),
            (String = "text/html"),
        )),
        (status = 404, description = "OIDC sign-in is disabled, the provider is gone, or the elevated user no longer exists. Browsers get an HTML page; a request that asks for JSON (`Accept` or `Content-Type`) gets the standard error body.", content(
            (crate::http_error::ErrorJson = "application/json"),
            (String = "text/html"),
        )),
        (status = 500, description = "The transaction, the identities or the user could not be read or stored. Browsers get an HTML page; a request that asks for JSON (`Accept` or `Content-Type`) gets the standard error body.", content(
            (crate::http_error::ErrorJson = "application/json"),
            (String = "text/html"),
        )),
        (status = 502, description = "The provider's discovery, token, keys or userinfo endpoint failed, or its tokens were unusable. Browsers get an HTML page; a request that asks for JSON (`Accept` or `Content-Type`) gets the standard error body.", content(
            (crate::http_error::ErrorJson = "application/json"),
            (String = "text/html"),
        )),
    ),
)]
#[doc(hidden)]
#[allow(clippy::missing_errors_doc)] // Its doc comment is the route's OpenAPI description.
pub async fn callback_post(
    State(state): State<Arc<AppState>>,
    ClientIp(client): ClientIp,
    headers: HeaderMap,
    Form(form): Form<CallbackParams>,
) -> Result<Response, StatusCode> {
    finish_callback(&state, &client, &headers, form).await
}

/// Consumes one-time RP state, verifies tokens, then provisions or elevates.
///
/// # Arguments
///
/// * `state` - Daemon state.
/// * `client` - The client's throttle key; a completed sign-in makes it
///   known to the account.
/// * `headers` - Request headers.
/// * `q` - What the provider sent back.
///
/// # Errors
///
/// Returns the HTTP status the route answers with when the caller is not allowed, the request is malformed or the store fails.
#[doc(hidden)]
pub async fn finish_callback(
    state: &AppState,
    client: &str,
    headers: &HeaderMap,
    q: CallbackParams,
) -> Result<Response, StatusCode> {
    if q.error.is_some() {
        return Ok(sso_error_redirect("/?sso_error=denied"));
    }
    let code = q
        .code
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or(StatusCode::BAD_REQUEST)?;
    let state_raw = q
        .state
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or(StatusCode::BAD_REQUEST)?;
    let tx_cookie = cookie_value(headers, OIDC_TX_COOKIE);
    if tx_cookie.as_deref() != Some(state_raw) {
        return Ok(sso_error_redirect("/?sso_error=csrf"));
    }
    let library = state.library_snapshot().await;
    let Some(OidcRpState {
        provider_id,
        pkce_verifier: verifier,
        nonce,
        purpose,
        user_id: elevate_user_id,
        created_at: started_at,
    }) = library
        .take_oidc_rp_state(
            &hash_token(state_raw),
            &bookclerk_library::ConsumeCallId::new(),
        )
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
    else {
        return Ok(sso_error_redirect("/?sso_error=expired"));
    };
    let cfg = state.config.read().await;
    let Some(provider) = cfg.auth.oidc.provider(&provider_id).cloned() else {
        return Err(StatusCode::NOT_FOUND);
    };
    let origin = crate::origin::sign_in_return_origin(&cfg, Some(headers));
    let global_domains = cfg.auth.oidc.allowed_email_domains.clone();
    drop(cfg);
    let endpoints = resolve_endpoints(&provider)
        .await
        .map_err(|_| StatusCode::BAD_GATEWAY)?;
    let secret = client_secret(state, &provider).await;
    let redirect_uri = oidc_callback_url(&origin);
    let token_json = exchange_code(
        &endpoints.token,
        &provider.client_id,
        secret.as_deref(),
        code,
        &redirect_uri,
        &verifier,
    )
    .await
    .map_err(|_| StatusCode::BAD_GATEWAY)?;
    let access_token = token_json.get("access_token").and_then(Value::as_str);
    let id_token = token_json.get("id_token").and_then(Value::as_str);
    let preset = provider.social_preset().unwrap_or("");
    let requires_id_token = matches!(preset, "google" | "apple" | "")
        || provider.effective_scopes().iter().any(|s| s == "openid");

    let mut verified_claims = None;
    if requires_id_token {
        let id_token = id_token.ok_or(StatusCode::BAD_GATEWAY)?;
        let jwks_uri = endpoints
            .jwks_uri
            .as_deref()
            .ok_or(StatusCode::BAD_GATEWAY)?;
        match verify_id_token(
            id_token,
            jwks_uri,
            &endpoints.issuer,
            provider.client_id.trim(),
            &nonce,
            &endpoints.id_token_signing_algs,
        )
        .await
        {
            Ok(claims) => verified_claims = Some(claims),
            Err(()) => {
                return Ok(sso_error_redirect("/?sso_error=nonce"));
            }
        }
    }

    let userinfo = if let Some(token) = access_token {
        fetch_userinfo(&endpoints.userinfo, token)
            .await
            .unwrap_or(Value::Null)
    } else {
        Value::Null
    };

    let mut profile = match preset {
        "github" => {
            let email = if let Some(token) = access_token {
                fetch_github_verified_email(token).await.ok().flatten()
            } else {
                None
            };
            UpstreamProfile::from_github_user(&userinfo, email)
        }
        "discord" => UpstreamProfile::from_discord(&userinfo),
        _ => {
            let claims = verified_claims.as_ref().ok_or(StatusCode::BAD_GATEWAY)?;
            UpstreamProfile::from_oidc(claims, &userinfo)
        }
    }
    .ok_or(StatusCode::BAD_GATEWAY)?;
    if let Some(claims) = verified_claims.as_ref() {
        if let Some(info_sub) = json_subject(userinfo.get("sub")) {
            let claim_sub = json_subject(claims.get("sub")).unwrap_or_default();
            if info_sub != claim_sub {
                return Ok(sso_error_redirect("/?sso_error=sub"));
            }
        }
    }
    if preset == "apple" {
        if let Some(user_json) = q.user.as_deref() {
            profile.merge_apple_user_json(user_json);
        }
    }
    if purpose == "elevate" {
        let user_id = elevate_user_id.ok_or(StatusCode::BAD_REQUEST)?;
        let expected = format!("{}|{}", provider.portal_provider(), profile.sub);
        let linked = library
            .list_portal_identities_for_user(user_id)
            .await
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        let ok = linked.iter().any(|p| {
            p.provider == provider.portal_provider() && p.external_user_id == profile.sub
                || format!("{}|{}", p.provider, p.external_user_id) == expected
        });
        if !ok {
            return Ok(sso_error_redirect("/settings?sso_error=mismatch"));
        }
        let user = library
            .get_user(user_id)
            .await
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
            .ok_or(StatusCode::NOT_FOUND)?;
        if user.role != UserRole::Owner {
            return Err(StatusCode::FORBIDDEN);
        }
        let fresh = chrono::DateTime::parse_from_rfc3339(&started_at).is_ok_and(|started_at| {
            bookclerk_library::signed_in_since(
                verified_claims.as_ref(),
                started_at.to_utc(),
                Utc::now(),
            )
        });
        if !fresh {
            tracing::warn!(
                user_id = user.id,
                provider = provider.id.trim(),
                "operator access refused: the provider did not confirm a fresh sign-in"
            );
            let _ = library
                .insert_security_audit_event(
                    &format!("user:{}", user.id),
                    "elevate_failed",
                    Some(r#"{"reason":"stale_provider_sign_in"}"#),
                )
                .await;
            return Ok(sso_error_redirect(STEP_UP_NOT_FRESH));
        }
        let res = issue_elevation(state, &library, user.id, headers).await?;
        if res.status() == StatusCode::OK {
            if let Some(cookie) = res.headers().get(header::SET_COOKIE).cloned() {
                return Ok((
                    StatusCode::SEE_OTHER,
                    [
                        (header::SET_COOKIE, cookie),
                        (
                            header::LOCATION,
                            axum::http::HeaderValue::from_static("/settings"),
                        ),
                    ],
                )
                    .into_response());
            }
        }
        return Ok(res);
    }

    match provision_user(
        state,
        &library,
        &provider,
        &global_domains,
        &profile,
        verified_claims.as_ref(),
        &userinfo,
    )
    .await
    {
        Ok(user) => {
            if matches!(user.status, UserStatus::Disabled) {
                return Ok(sso_error_redirect("/?sso_error=disabled"));
            }
            let issued =
                issue_portal_session(state, &library, &user, headers, "oidc_login").await?;
            state
                .auth_snapshot()
                .await
                .remember_sign_in_client(&library, SignInAccount::User(user.id), client)
                .await;
            if let Some(cookie) = issued.headers().get(header::SET_COOKIE).cloned() {
                return Ok((
                    StatusCode::SEE_OTHER,
                    [
                        (header::SET_COOKIE, cookie),
                        (header::LOCATION, axum::http::HeaderValue::from_static("/")),
                    ],
                )
                    .into_response());
            }
            Ok(issued)
        }
        Err(ProvisionError::Denied) => Ok(sso_error_redirect("/?sso_error=no_role")),
        Err(ProvisionError::Conflict) => Ok(sso_error_redirect("/?sso_error=conflict")),
        Err(ProvisionError::Internal) => Err(StatusCode::INTERNAL_SERVER_ERROR),
    }
}

/// Application outcomes from JIT/link that become SSO error redirects.
#[doc(hidden)]
pub enum ProvisionError {
    /// Caller is not allowed to sign in (allowlist, domain, invite-only, disabled).
    Denied,
    /// Identity or email is already linked to a different user.
    Conflict,
    /// Library/DB failure while creating or linking the user.
    Internal,
}

/// JIT-creates, email-links, or role-syncs a portal user from a verified IdP profile.
///
/// # Errors
///
/// Returns the provisioning error when the user cannot be created or linked.
#[doc(hidden)]
pub async fn provision_user(
    state: &AppState,
    library: &bookclerk_library::LibraryStore,
    provider: &OidcProviderConfig,
    global_domains: &[String],
    profile: &UpstreamProfile,
    verified_claims: Option<&Value>,
    userinfo: &Value,
) -> Result<UserRecord, ProvisionError> {
    let portal_provider = provider.portal_provider();
    let verified_email = profile.verified_email();
    if !email_domain_allowed(verified_email, global_domains) {
        return Err(ProvisionError::Denied);
    }
    if !matches!(provider.provision, OidcProvisionMode::Allowlist)
        && !email_domain_allowed(verified_email, &provider.allowed_email_domains)
    {
        return Err(ProvisionError::Denied);
    }
    let claim_values = collect_role_claims(verified_claims, userinfo, &provider.role_claim);
    let mapped = resolve_mapped_role(&provider.role_map, &claim_values);
    let desired_role = match provider.provision {
        OidcProvisionMode::MappedRole => {
            let raw = mapped.as_deref().ok_or(ProvisionError::Denied)?;
            UserRole::parse(raw).ok_or(ProvisionError::Denied)?
        }
        OidcProvisionMode::Any => mapped
            .as_deref()
            .and_then(UserRole::parse)
            .unwrap_or_else(|| UserRole::parse(&provider.default_role).unwrap_or(UserRole::Member)),
        OidcProvisionMode::Allowlist => {
            if !allowlist_permits(
                verified_email,
                &profile.sub,
                &provider.allowed_emails,
                &provider.allowed_email_domains,
                &provider.allowed_subjects,
                global_domains,
            ) {
                return Err(ProvisionError::Denied);
            }
            mapped
                .as_deref()
                .and_then(UserRole::parse)
                .unwrap_or_else(|| {
                    UserRole::parse(&provider.default_role).unwrap_or(UserRole::Member)
                })
        }
        OidcProvisionMode::InviteOnly => mapped
            .as_deref()
            .and_then(UserRole::parse)
            .unwrap_or(UserRole::Member),
    };

    if let Some(existing) = library
        .get_portal_identity(&portal_provider, &profile.sub)
        .await
        .map_err(|_| ProvisionError::Internal)?
    {
        let uid = existing.user_id.ok_or(ProvisionError::Internal)?;
        let mut user = library
            .get_user(uid)
            .await
            .map_err(|_| ProvisionError::Internal)?
            .ok_or(ProvisionError::Internal)?;
        if (matches!(provider.provision, OidcProvisionMode::MappedRole) || mapped.is_some())
            && user.role != desired_role
        {
            match library.set_user_role(user.id, desired_role).await {
                Ok(updated) => user = updated,
                Err(LibraryError::LastOwner) => {
                    let _ = library
                        .insert_security_audit_event(
                            &format!("user:{}", user.id),
                            "oidc_role_sync_blocked",
                            Some(r#"{"reason":"last_owner"}"#),
                        )
                        .await;
                }
                Err(_) => return Err(ProvisionError::Internal),
            }
        }
        refresh_profile(library, &user, profile).await?;
        persist_sso_picture(library, &portal_provider, profile).await;
        return library
            .get_user(user.id)
            .await
            .map_err(|_| ProvisionError::Internal)?
            .ok_or(ProvisionError::Internal);
    }

    if provider.link_by_email {
        if let Some(email) = verified_email {
            if let Some(existing) = library
                .get_user_by_email(email)
                .await
                .map_err(|_| ProvisionError::Internal)?
            {
                if matches!(existing.status, UserStatus::Disabled) {
                    return Err(ProvisionError::Denied);
                }
                library
                    .link_portal_identity_to_user(
                        &portal_provider,
                        &profile.sub,
                        existing.id,
                        profile.name.as_deref(),
                    )
                    .await
                    .map_err(|_| ProvisionError::Conflict)?;
                let mut user = existing;
                if (matches!(provider.provision, OidcProvisionMode::MappedRole) || mapped.is_some())
                    && user.role != desired_role
                {
                    match library.set_user_role(user.id, desired_role).await {
                        Ok(updated) => user = updated,
                        Err(LibraryError::LastOwner) => {}
                        Err(_) => return Err(ProvisionError::Internal),
                    }
                }
                refresh_profile(library, &user, profile).await?;
                persist_sso_picture(library, &portal_provider, profile).await;
                return library
                    .get_user(user.id)
                    .await
                    .map_err(|_| ProvisionError::Internal)?
                    .ok_or(ProvisionError::Internal);
            }
        }
    }

    if matches!(provider.provision, OidcProvisionMode::InviteOnly) {
        return Err(ProvisionError::Denied);
    }

    let user = library
        .create_user_with_profile(
            desired_role,
            profile.name.as_deref(),
            None,
            verified_email,
            None,
        )
        .await
        .map_err(|_| ProvisionError::Conflict)?;
    library
        .link_portal_identity_to_user(
            &portal_provider,
            &profile.sub,
            user.id,
            profile.name.as_deref(),
        )
        .await
        .map_err(|_| ProvisionError::Internal)?;
    persist_sso_picture(library, &portal_provider, profile).await;
    let _ = library
        .insert_security_audit_event(
            &format!("user:{}", user.id),
            "oidc_jit",
            Some(&format!(
                r#"{{"provider":"{}","role":"{}"}}"#,
                provider.id,
                desired_role.as_str()
            )),
        )
        .await;
    let _ = state;
    Ok(user)
}

/// Updates display name and verified email when the IdP profile changed.
///
/// # Errors
///
/// Returns the provisioning error when the user cannot be created or linked.
#[doc(hidden)]
pub async fn refresh_profile(
    library: &bookclerk_library::LibraryStore,
    user: &UserRecord,
    profile: &UpstreamProfile,
) -> Result<(), ProvisionError> {
    if let Some(name) = profile
        .name
        .as_deref()
        .filter(|&n| user.display_name.as_deref() != Some(n))
    {
        let _ = library.set_user_display_name(user.id, Some(name)).await;
    }
    if let Some(email) = profile
        .verified_email()
        .filter(|&e| user.email.as_deref() != Some(e))
    {
        let _ = library.set_user_email(user.id, Some(email)).await;
    }
    Ok(())
}

/// Best-effort persist of the IdP picture onto the portal identity row.
#[doc(hidden)]
pub async fn persist_sso_picture(
    library: &bookclerk_library::LibraryStore,
    portal_provider: &str,
    profile: &UpstreamProfile,
) {
    let Some(url) = profile.picture_url.as_deref() else {
        return;
    };
    let _ = library
        .set_portal_identity_picture(portal_provider, &profile.sub, Some(url))
        .await;
}

/// Resolved authorize, token, userinfo, and JWKS URLs for one IdP.
#[doc(hidden)]
pub struct Endpoints {
    /// Authorization endpoint used for the browser redirect.
    pub authorize: String,
    /// Token endpoint used for the authorization-code exchange.
    token: String,
    /// UserInfo URL; empty for Apple (profile comes from the id_token).
    userinfo: String,
    /// JWKS URL for id_token signature verification; absent for GitHub/Discord.
    jwks_uri: Option<String>,
    /// Expected `iss` claim; discovery fails closed if it disagrees with the well-known issuer.
    issuer: String,
    /// Allowed id_token signing algorithms from discovery or the Apple preset.
    id_token_signing_algs: Vec<CoreJwsSigningAlgorithm>,
}

/// Uses a social preset or OpenID discovery; fails closed on issuer mismatch.
///
/// # Errors
///
/// Returns `Err(())` when the value cannot be read or verified; the caller turns that into its own refusal.
#[allow(clippy::result_unit_err)] // Public only for the daemon crate; the move kept its signature.
#[doc(hidden)]
pub async fn resolve_endpoints(provider: &OidcProviderConfig) -> Result<Endpoints, ()> {
    match provider.social_preset() {
        Some("google") => {
            return discovery("https://accounts.google.com").await;
        }
        Some("github") => {
            return Ok(Endpoints {
                authorize: "https://github.com/login/oauth/authorize".into(),
                token: "https://github.com/login/oauth/access_token".into(),
                userinfo: "https://api.github.com/user".into(),
                jwks_uri: None,
                issuer: String::from("https://github.com"),
                id_token_signing_algs: Vec::new(),
            });
        }
        Some("apple") => {
            return Ok(Endpoints {
                authorize: "https://appleid.apple.com/auth/authorize".into(),
                token: "https://appleid.apple.com/auth/token".into(),
                userinfo: String::new(),
                jwks_uri: Some("https://appleid.apple.com/auth/keys".into()),
                issuer: String::from("https://appleid.apple.com"),
                id_token_signing_algs: vec![CoreJwsSigningAlgorithm::RsaSsaPkcs1V15Sha256],
            });
        }
        Some("discord") => {
            return Ok(Endpoints {
                authorize: "https://discord.com/api/oauth2/authorize".into(),
                token: "https://discord.com/api/oauth2/token".into(),
                userinfo: "https://discord.com/api/users/@me".into(),
                jwks_uri: None,
                issuer: String::from("https://discord.com"),
                id_token_signing_algs: Vec::new(),
            });
        }
        _ => {}
    }
    let issuer = provider
        .issuer
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or(())?;
    discovery(issuer).await
}

/// Reqwest client that refuses redirects (token/userinfo must not hop).
///
/// Built once per process and cloned, so sign-ins reuse the provider's TLS
/// connections. It holds no cookies and no default headers.
pub(crate) fn http_client() -> Result<reqwest::Client, ()> {
    static SHARED: std::sync::Mutex<Option<reqwest::Client>> = std::sync::Mutex::new(None);
    let mut shared = SHARED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(client) = shared.as_ref() {
        return Ok(client.clone());
    }
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|_| ())?;
    *shared = Some(client.clone());
    Ok(client)
}

/// Fetches `/.well-known/openid-configuration` and checks the returned issuer.
///
/// # Errors
///
/// Returns `Err(())` when the value cannot be read or verified; the caller turns that into its own refusal.
#[allow(clippy::result_unit_err)] // Public only for the daemon crate; the move kept its signature.
#[doc(hidden)]
pub async fn discovery(issuer: &str) -> Result<Endpoints, ()> {
    let issuer = issuer.trim().trim_end_matches('/');
    let url = format!("{issuer}/.well-known/openid-configuration");
    let resp: Value = http_client()?
        .get(&url)
        .header(reqwest::header::ACCEPT, "application/json")
        .send()
        .await
        .map_err(|_| ())?
        .error_for_status()
        .map_err(|_| ())?
        .json()
        .await
        .map_err(|_| ())?;
    let metadata: CoreProviderMetadata = serde_json::from_value(resp).map_err(|_| ())?;
    let discovered = metadata.issuer().as_str().trim_end_matches('/');
    if discovered != issuer {
        return Err(());
    }
    Ok(Endpoints {
        authorize: metadata.authorization_endpoint().as_str().to_string(),
        token: metadata.token_endpoint().ok_or(())?.as_str().to_string(),
        userinfo: metadata
            .userinfo_endpoint()
            .map(|u| u.as_str().to_string())
            .unwrap_or_default(),
        jwks_uri: Some(metadata.jwks_uri().as_str().to_string()),
        issuer: metadata.issuer().as_str().to_string(),
        id_token_signing_algs: metadata.id_token_signing_alg_values_supported().clone(),
    })
}

/// POSTs the authorization code and PKCE verifier to the token endpoint.
///
/// # Errors
///
/// Returns `Err(())` when the value cannot be read or verified; the caller turns that into its own refusal.
#[allow(clippy::result_unit_err)] // Public only for the daemon crate; the move kept its signature.
#[doc(hidden)]
pub async fn exchange_code(
    token_url: &str,
    client_id: &str,
    client_secret: Option<&str>,
    code: &str,
    redirect_uri: &str,
    verifier: &str,
) -> Result<Value, ()> {
    let mut form = vec![
        ("grant_type", "authorization_code"),
        ("code", code),
        ("redirect_uri", redirect_uri),
        ("client_id", client_id),
        ("code_verifier", verifier),
    ];
    if let Some(secret) = client_secret {
        form.push(("client_secret", secret));
    }
    let resp = http_client()?
        .post(token_url)
        .header(header::ACCEPT, "application/json")
        .form(&form)
        .send()
        .await
        .map_err(|_| ())?
        .error_for_status()
        .map_err(|_| ())?;
    resp.json().await.map_err(|_| ())
}

/// GETs UserInfo with the access token; fails when the URL is empty.
///
/// # Errors
///
/// Returns `Err(())` when the value cannot be read or verified; the caller turns that into its own refusal.
#[allow(clippy::result_unit_err)] // Public only for the daemon crate; the move kept its signature.
#[doc(hidden)]
pub async fn fetch_userinfo(url: &str, access_token: &str) -> Result<Value, ()> {
    if url.trim().is_empty() {
        return Err(());
    }
    http_client()?
        .get(url)
        .bearer_auth(access_token)
        .header(header::ACCEPT, "application/json")
        .header(header::USER_AGENT, "bookclerk")
        .send()
        .await
        .map_err(|_| ())?
        .error_for_status()
        .map_err(|_| ())?
        .json()
        .await
        .map_err(|_| ())
}

/// Resolves the client secret from env, TOML, or a sealed store row (Apple mints a JWT).
#[doc(hidden)]
pub async fn client_secret(state: &AppState, provider: &OidcProviderConfig) -> Option<String> {
    if provider.social_preset() == Some("apple") {
        return apple_client_secret(state, provider).await;
    }
    if let Some(v) = bookclerk_config::secret_var(&oidc_client_secret_env_key(&provider.id)) {
        let trimmed = v.trim().to_string();
        if !trimmed.is_empty() {
            return Some(trimmed);
        }
    }
    if let Some(s) = provider
        .client_secret
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return Some(s.to_string());
    }
    let library = state.library_snapshot().await;
    let generation = live_oidc_generation(state).await;
    let store = bookclerk_library::SecretStore::new(library.db());
    if let Ok(Some(row)) = store
        .get(
            bookclerk_library::secret_kind::OIDC_CLIENT,
            Some("oidc"),
            bookclerk_library::secret_account_type::OPERATOR,
            Some("operator"),
            &oidc_secret_store_name(provider.id.trim(), generation),
        )
        .await
    {
        if let Ok(plain) = bookclerk_library::unseal_secret(&row) {
            let s = String::from_utf8_lossy(&plain).trim().to_string();
            if !s.is_empty() {
                return Some(s);
            }
        }
    }
    None
}

/// Unseals one operator `oidc_client` row; returns `None` if missing or unseal fails.
#[doc(hidden)]
pub async fn load_named_secret(state: &AppState, name: &str) -> Option<String> {
    let library = state.library_snapshot().await;
    let store = SecretStore::new(library.db());
    let row = store
        .get(
            secret_kind::OIDC_CLIENT,
            Some("oidc"),
            secret_account_type::OPERATOR,
            Some("operator"),
            name.trim(),
        )
        .await
        .ok()
        .flatten()?;
    let plain = bookclerk_library::unseal_secret(&row).ok()?;
    let s = String::from_utf8_lossy(&plain).trim().to_string();
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}

/// Resolves the Apple PEM from env, TOML, or the sealed store (operator-only).
#[doc(hidden)]
pub async fn apple_private_key_pem(
    state: &AppState,
    provider: &OidcProviderConfig,
) -> Option<String> {
    if let Some(v) = bookclerk_config::secret_var(&oidc_apple_private_key_env_key(&provider.id)) {
        let trimmed = v.trim().to_string();
        if !trimmed.is_empty() {
            return Some(trimmed);
        }
    }
    if let Some(s) = provider
        .apple_private_key
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return Some(s.to_string());
    }
    load_named_secret(
        state,
        &oidc_secret_store_name(
            &apple_key_secret_name(&provider.id),
            live_oidc_generation(state).await,
        ),
    )
    .await
}

/// Mints a 30-day Apple client-secret JWT from team id, key id, and the PEM.
#[doc(hidden)]
pub async fn apple_client_secret(
    state: &AppState,
    provider: &OidcProviderConfig,
) -> Option<String> {
    let team_id = provider
        .apple_team_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    let key_id = provider
        .apple_key_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    let pem = apple_private_key_pem(state, provider).await?;
    let now = Utc::now().timestamp();
    apple_client_secret_jwt(
        team_id,
        key_id,
        provider.client_id.trim(),
        &pem,
        now,
        now + 86400 * 30,
    )
    .ok()
}

/// Loads GitHub `/user/emails` and returns the primary verified address.
///
/// # Errors
///
/// Returns `Err(())` when the value cannot be read or verified; the caller turns that into its own refusal.
#[allow(clippy::result_unit_err)] // Public only for the daemon crate; the move kept its signature.
#[doc(hidden)]
pub async fn fetch_github_verified_email(access_token: &str) -> Result<Option<String>, ()> {
    let emails: Value = http_client()?
        .get("https://api.github.com/user/emails")
        .bearer_auth(access_token)
        .header(header::ACCEPT, "application/json")
        .header(header::USER_AGENT, "bookclerk")
        .send()
        .await
        .map_err(|_| ())?
        .error_for_status()
        .map_err(|_| ())?
        .json()
        .await
        .map_err(|_| ())?;
    Ok(github_verified_email(&emails))
}

/// Gathers role/group strings from userinfo, id_token, and Keycloak `realm_access.roles`.
#[doc(hidden)]
pub fn collect_role_claims(
    verified_claims: Option<&Value>,
    userinfo: &Value,
    claim: &str,
) -> Vec<String> {
    let mut out = Vec::new();
    push_claim_values(userinfo, claim, &mut out);
    if let Some(claims) = verified_claims {
        push_claim_values(claims, claim, &mut out);
        if let Some(roles) = claims
            .pointer("/realm_access/roles")
            .and_then(Value::as_array)
        {
            for v in roles {
                if let Some(s) = v.as_str() {
                    out.push(s.to_string());
                }
            }
        }
    }
    out
}

/// Appends a string or string-array claim onto the role-mapping input.
#[doc(hidden)]
pub fn push_claim_values(obj: &Value, claim: &str, out: &mut Vec<String>) {
    match obj.get(claim) {
        Some(Value::String(s)) => out.push(s.clone()),
        Some(Value::Array(arr)) => {
            for v in arr {
                if let Some(s) = v.as_str() {
                    out.push(s.to_string());
                }
            }
        }
        _ => {}
    }
}

/// S256 PKCE challenge (`BASE64URL(SHA256(verifier))`).
#[doc(hidden)]
pub fn pkce_challenge(verifier: &str) -> String {
    let digest = Sha256::digest(verifier.as_bytes());
    URL_SAFE_NO_PAD.encode(digest)
}

/// Cryptographic random bytes encoded as unpadded URL-safe Base64.
#[doc(hidden)]
pub fn random_b64url(nbytes: usize) -> String {
    let mut buf = vec![0u8; nbytes];
    rand::rng().fill_bytes(&mut buf);
    URL_SAFE_NO_PAD.encode(buf)
}

/// Percent-encodes a query value, leaving RFC 3986 unreserved characters.
#[doc(hidden)]
pub fn urlencoding(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    #[test]
    fn pkce_is_s256() {
        let v = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        assert_eq!(
            pkce_challenge(v),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }

    #[test]
    fn mapped_role_from_userinfo_groups() {
        let mut map = BTreeMap::new();
        map.insert("bookclerk-admins".into(), "administrator".into());
        map.insert("bookclerk-users".into(), "member".into());
        let info = serde_json::json!({"groups": ["bookclerk-users", "bookclerk-admins"]});
        let claims = collect_role_claims(None, &info, "groups");
        assert_eq!(
            resolve_mapped_role(&map, &claims).as_deref(),
            Some("administrator")
        );
    }

    #[test]
    fn urlencoding_percent_encodes_space() {
        assert_eq!(urlencoding("openid profile"), "openid%20profile");
    }
}
