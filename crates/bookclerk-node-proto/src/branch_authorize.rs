//! The authorization request of a joining branch: the query
//! `/oidc/authorize` forwards to the SPA page `/join/approve` for the
//! built-in public client [`BRANCH_CLIENT_ID`], how it is parsed and why it
//! may be malformed. The library's node API serves the flow; its OIDC
//! provider only checks the request before forwarding it.

use serde::Deserialize;

use crate::{
    is_branch_name, is_branch_redirect_uri, is_s256_challenge, BRANCH_CLIENT_ID, BRANCH_SCOPE,
};

/// Longest `state` a branch may send, in bytes.
const MAX_BRANCH_STATE_BYTES: usize = 512;

/// The authorization request a consent is for (the query `/oidc/authorize`
/// forwarded to `/join/approve`).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, utoipa::IntoParams, utoipa::ToSchema)]
#[into_params(parameter_in = Query)]
pub struct BranchAuthorizeParams {
    /// Must be [`BRANCH_CLIENT_ID`].
    #[schema(example = "bookclerk-branch")]
    pub client_id: String,
    /// Where the code goes: loopback or https.
    #[schema(example = "http://127.0.0.1:41923/enroll/callback")]
    pub redirect_uri: String,
    /// Must be `code`.
    #[schema(example = "code")]
    pub response_type: String,
    /// Must be [`BRANCH_SCOPE`].
    #[serde(default)]
    #[schema(example = "node:enroll")]
    pub scope: Option<String>,
    /// Echoed on the redirect.
    #[serde(default)]
    #[schema(example = "c3RhdGUtOGY2ZTJkMWE")]
    pub state: Option<String>,
    /// PKCE S256 challenge.
    #[schema(example = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM")]
    pub code_challenge: String,
    /// Must be `S256`.
    #[serde(default)]
    #[schema(example = "S256")]
    pub code_challenge_method: Option<String>,
    /// The name the branch asks to join as.
    #[serde(default)]
    #[schema(example = "study-mini")]
    pub branch_name: Option<String>,
    /// `1` when the joining install offers to join as a shared branch
    /// ([`crate::SHARED_BRANCH_OFFER_PARAM`]).
    #[serde(default)]
    #[schema(example = "1")]
    pub shared_branch_offer: Option<String>,
}

impl BranchAuthorizeParams {
    /// True when the joining install offered to join as a shared branch.
    #[must_use]
    pub fn shared_branch_offered(&self) -> bool {
        self.shared_branch_offer.as_deref() == Some("1")
    }
}

/// Parses an authorize query string (the raw query `/oidc/authorize`
/// received), sans-IO so the fuzz target drives the same code.
///
/// # Arguments
///
/// * `raw` - The query string, without the `?`.
///
/// # Returns
///
/// The parameters, or `None` when a parameter repeats, a required one is
/// missing, or the shape is wrong. Unknown parameters are ignored.
#[must_use]
pub fn parse_branch_query(raw: &str) -> Option<BranchAuthorizeParams> {
    let mut map = serde_json::Map::new();
    for (name, value) in url::form_urlencoded::parse(raw.as_bytes()) {
        if map
            .insert(
                name.into_owned(),
                serde_json::Value::String(value.into_owned()),
            )
            .is_some()
        {
            return None;
        }
    }
    serde_json::from_value(serde_json::Value::Object(map)).ok()
}

/// Why a branch authorization request is malformed, or `None` when the
/// library may show its consent page.
///
/// # Arguments
///
/// * `params` - The parsed request ([`parse_branch_query`]).
///
/// # Returns
///
/// A short reason, or `None`.
#[must_use]
pub fn branch_request_problem(params: &BranchAuthorizeParams) -> Option<&'static str> {
    if params.client_id != BRANCH_CLIENT_ID {
        return Some("unknown client");
    }
    if params.response_type != "code" {
        return Some("response_type must be code");
    }
    if params.code_challenge_method.as_deref() != Some("S256")
        || !is_s256_challenge(&params.code_challenge)
    {
        return Some("an S256 code challenge is required");
    }
    if params.scope.as_deref().map(str::trim) != Some(BRANCH_SCOPE) {
        return Some("scope must be node:enroll");
    }
    if !is_branch_redirect_uri(&params.redirect_uri) {
        return Some("the redirect URI must be a loopback or https URL");
    }
    if !params.branch_name.as_deref().is_some_and(is_branch_name) {
        return Some("the branch needs a name of 1 to 64 characters");
    }
    if params.state.as_deref().is_some_and(|state| {
        state.len() > MAX_BRANCH_STATE_BYTES || state.chars().any(char::is_control)
    }) {
        return Some("malformed state");
    }
    if params
        .shared_branch_offer
        .as_deref()
        .is_some_and(|offer| offer != "1")
    {
        return Some("malformed shared_branch_offer");
    }
    None
}
