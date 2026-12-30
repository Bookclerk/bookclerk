//! A provider's endpoints, and reading them from its discovery document.

use openidconnect::core::{CoreJwsSigningAlgorithm, CoreProviderMetadata};
use serde_json::Value;

/// Resolved authorize, token, userinfo, and JWKS URLs for one IdP.
#[derive(Debug, Clone)]
pub struct Endpoints {
    /// Authorization endpoint used for the browser redirect.
    pub authorize: String,
    /// Token endpoint used for the authorization-code exchange.
    pub token: String,
    /// UserInfo URL; empty for Apple (profile comes from the id_token).
    pub userinfo: String,
    /// JWKS URL for id_token signature verification; absent for GitHub/Discord.
    pub jwks_uri: Option<String>,
    /// Expected `iss` claim; discovery fails closed if it disagrees with the well-known issuer.
    pub issuer: String,
    /// Allowed id_token signing algorithms from discovery or the Apple preset.
    pub id_token_signing_algs: Vec<CoreJwsSigningAlgorithm>,
}

impl Endpoints {
    /// Reads a `/.well-known/openid-configuration` document.
    ///
    /// # Arguments
    ///
    /// * `issuer` - The configured issuer the document was fetched from. A
    ///   trailing `/` does not matter.
    /// * `document` - The document as the provider sent it.
    ///
    /// # Returns
    ///
    /// The endpoints, or `None` when the document is not provider metadata,
    /// names no token endpoint, or belongs to another issuer.
    #[must_use]
    pub fn from_discovery(issuer: &str, document: Value) -> Option<Self> {
        let metadata: CoreProviderMetadata = serde_json::from_value(document).ok()?;
        let discovered = metadata.issuer().as_str().trim_end_matches('/');
        if discovered != issuer.trim().trim_end_matches('/') {
            return None;
        }
        Some(Self {
            authorize: metadata.authorization_endpoint().as_str().to_string(),
            token: metadata.token_endpoint()?.as_str().to_string(),
            userinfo: metadata
                .userinfo_endpoint()
                .map(|u| u.as_str().to_string())
                .unwrap_or_default(),
            jwks_uri: Some(metadata.jwks_uri().as_str().to_string()),
            issuer: metadata.issuer().as_str().to_string(),
            id_token_signing_algs: metadata.id_token_signing_alg_values_supported().clone(),
        })
    }
}
