//! `POST /activity/<op>` and `POST /patrons/<op>` on the granted reverse
//! channel: a workerd isolate's `env.ACTIVITY` and `env.PATRONS` calls,
//! parsed and answered over plain byte slices.
//!
//! The isolate holds one grant token minted at `open` that reaches only
//! these and the calls of [`crate::granted_library`]. Every request is checked with the same
//! `bookclerk_plugin_abi::activity` rules the host applies again when it
//! serves `Activity` and `Patrons`, so a malformed call fails here with a
//! typed error and never reaches the host. Whether the operator approved a
//! call's scope is the host's check. Keeping parsing sans-IO lets the
//! `activity_route` fuzz target drive the code the bridge runs.

use std::rc::Rc;

use bookclerk_plugin_abi::activity::{
    check_activity_edit, check_activity_query, check_external_id, check_patron_link,
    check_patron_list, check_redeem_code,
};
use bookclerk_plugin_abi::{
    Activity, ActivityChanged, ActivityEdit, ActivityPage, ActivityQuery, PatronLinkParams,
    PatronLinkUrl, PatronListParams, PatronPage, Patrons, PluginError, RedeemCodeParams,
};
use serde::{Deserialize, Serialize};

/// Largest request body of a `[bindings]` call: a review at
/// `maxReviewTextBytes` and `maxReviewTitleBytes` with every character
/// escaped, plus room for the book and the patron. The ABI checks bound each
/// field once decoded; this only bounds the read.
pub const MAX_ACTIVITY_ROUTE_BODY_BYTES: u32 = 64 * 1024;

/// Paths the route serves.
pub const ACTIVITY_ROUTE_PATHS: [&str; 7] = [
    "/activity/list",
    "/activity/change",
    "/patrons/list",
    "/patrons/link",
    "/patrons/linked",
    "/patrons/unlink",
    "/patrons/redeem",
];

/// The host stubs behind `env.ACTIVITY` and `env.PATRONS`; the one the operator approved
/// nothing for is absent.
#[derive(Clone, Default)]
pub struct ActivityGrant {
    /// Host side of `env.ACTIVITY`.
    pub activity: Option<Rc<dyn Activity>>,
    /// Host side of `env.PATRONS`.
    pub patrons: Option<Rc<dyn Patrons>>,
}

/// `POST /patrons/linked` and `POST /patrons/unlink` body.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RouteExternalId {
    /// The outside account's own id.
    pub external_id: String,
}

/// One checked `env.ACTIVITY` or `env.PATRONS` call, ready for the host.
#[derive(Debug, Clone, PartialEq)]
pub enum ActivityCall {
    /// `Activity.list`.
    List(ActivityQuery),
    /// `Activity.change`.
    Change(Box<ActivityEdit>),
    /// `Patrons.list`.
    Patrons(PatronListParams),
    /// `Patrons.linkUrl`.
    Link(PatronLinkParams),
    /// `Patrons.linked`.
    Linked(String),
    /// `Patrons.unlink`.
    Unlink(String),
    /// `Patrons.redeemCode`.
    Redeem(RedeemCodeParams),
}

/// What the host answered one [`ActivityCall`] with.
#[derive(Debug, Clone, PartialEq)]
pub enum ActivityReply {
    /// A page of activity.
    Page(ActivityPage),
    /// What a change came to.
    Changed(ActivityChanged),
    /// A page of patrons.
    Patrons(PatronPage),
    /// A one-time link address.
    Link(PatronLinkUrl),
    /// The linked patron, or none; for a link code, whom it linked.
    Linked(Option<String>),
    /// A link was removed.
    Done,
}

/// Decodes `body` as the JSON object of one call.
///
/// Serde would also read a struct from a JSON array of its fields in order;
/// the route takes only an object, so the shape is checked first.
pub(crate) fn decode<T: serde::de::DeserializeOwned>(
    path: &str,
    body: &[u8],
) -> Result<T, PluginError> {
    let malformed =
        |err: serde_json::Error| PluginError::invalid_params(format!("malformed {path}: {err}"));
    let value: serde_json::Value = serde_json::from_slice(body).map_err(malformed)?;
    if !value.is_object() {
        return Err(PluginError::invalid_params(format!(
            "malformed {path}: the body must be a JSON object"
        )));
    }
    serde_json::from_value(value).map_err(malformed)
}

/// Parses and checks one call.
///
/// # Arguments
///
/// * `path` - Request path, one of [`ACTIVITY_ROUTE_PATHS`].
/// * `body` - Request body bytes, already bounded by
///   [`MAX_ACTIVITY_ROUTE_BODY_BYTES`].
///
/// # Returns
///
/// The call, with every field within the ABI limits.
///
/// # Errors
///
/// Returns `not_found` for a path the route does not serve, and
/// `invalid_params` or `invalid_cursor` for malformed JSON or a field the
/// ABI refuses.
pub fn parse_activity_call(path: &str, body: &[u8]) -> Result<ActivityCall, PluginError> {
    match path {
        "/activity/list" => {
            let query: ActivityQuery = decode(path, body)?;
            check_activity_query(&query)?;
            Ok(ActivityCall::List(query))
        }
        "/activity/change" => {
            let edit: ActivityEdit = decode(path, body)?;
            check_activity_edit(&edit)?;
            Ok(ActivityCall::Change(Box::new(edit)))
        }
        "/patrons/list" => {
            let params: PatronListParams = decode(path, body)?;
            check_patron_list(&params)?;
            Ok(ActivityCall::Patrons(params))
        }
        "/patrons/link" => {
            let params: PatronLinkParams = decode(path, body)?;
            check_patron_link(&params)?;
            Ok(ActivityCall::Link(params))
        }
        "/patrons/linked" => {
            let route: RouteExternalId = decode(path, body)?;
            check_external_id(&route.external_id)?;
            Ok(ActivityCall::Linked(route.external_id))
        }
        "/patrons/unlink" => {
            let route: RouteExternalId = decode(path, body)?;
            check_external_id(&route.external_id)?;
            Ok(ActivityCall::Unlink(route.external_id))
        }
        "/patrons/redeem" => {
            let params: RedeemCodeParams = decode(path, body)?;
            check_redeem_code(&params)?;
            Ok(ActivityCall::Redeem(params))
        }
        other => Err(PluginError::not_found(format!(
            "unknown activity operation {other:?}"
        ))),
    }
}

/// Hands a checked call to the host.
///
/// # Errors
///
/// `forbidden` when the grant does not carry the binding the call is for,
/// else the host's error.
pub(crate) async fn run_activity_call(
    grant: &ActivityGrant,
    call: ActivityCall,
) -> Result<ActivityReply, PluginError> {
    let activity = || {
        grant
            .activity
            .as_ref()
            .ok_or_else(|| PluginError::forbidden("activity not granted"))
    };
    let patrons = || {
        grant
            .patrons
            .as_ref()
            .ok_or_else(|| PluginError::forbidden("patrons not granted"))
    };
    Ok(match call {
        ActivityCall::List(query) => ActivityReply::Page(activity()?.list(query).await?),
        ActivityCall::Change(edit) => ActivityReply::Changed(activity()?.change(*edit).await?),
        ActivityCall::Patrons(params) => ActivityReply::Patrons(patrons()?.list(params).await?),
        ActivityCall::Link(params) => ActivityReply::Link(patrons()?.link_url(params).await?),
        ActivityCall::Linked(id) => ActivityReply::Linked(patrons()?.linked(id).await?),
        ActivityCall::Unlink(id) => {
            patrons()?.unlink(id).await?;
            ActivityReply::Done
        }
        ActivityCall::Redeem(params) => {
            ActivityReply::Linked(patrons()?.redeem_code(params).await?)
        }
    })
}

/// `linked` and `redeem` reply body.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LinkedBody<'a> {
    /// The patron's id, or `null` when the account is linked to nobody and
    /// for a library's link code.
    patron_id: Option<&'a str>,
}

/// Encodes a host answer as the route's JSON reply body: the answer's own
/// ABI shape, `{"patronId": ...}` for `linked` and `redeem`, and `{}` for `unlink`.
///
/// # Errors
///
/// Returns the serializer's error, which a well-formed answer never produces.
pub fn activity_reply_json(reply: &ActivityReply) -> serde_json::Result<Vec<u8>> {
    match reply {
        ActivityReply::Page(page) => serde_json::to_vec(page),
        ActivityReply::Changed(changed) => serde_json::to_vec(changed),
        ActivityReply::Patrons(page) => serde_json::to_vec(page),
        ActivityReply::Link(link) => serde_json::to_vec(link),
        ActivityReply::Linked(patron) => serde_json::to_vec(&LinkedBody {
            patron_id: patron.as_deref(),
        }),
        ActivityReply::Done => Ok(b"{}".to_vec()),
    }
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use bookclerk_plugin_abi::{ActivityChange, PluginErrorCode};

    use super::*;

    #[test]
    fn every_operation_parses() {
        for (path, body) in [
            ("/activity/list", r#"{"kind":"wish","limit":5}"#),
            (
                "/activity/change",
                r#"{"patronId":"7","change":{"kind":"removeWish","value":{"asin":"B000000001"}}}"#,
            ),
            ("/patrons/list", "{}"),
            ("/patrons/link", r#"{"externalId":"42","label":"riley"}"#),
            ("/patrons/linked", r#"{"externalId":"42"}"#),
            ("/patrons/unlink", r#"{"externalId":"42"}"#),
            (
                "/patrons/redeem",
                r#"{"kind":"patron","code":"abcd-2345","externalId":"42","label":"riley"}"#,
            ),
        ] {
            assert!(ACTIVITY_ROUTE_PATHS.contains(&path));
            parse_activity_call(path, body.as_bytes()).expect(path);
        }
    }

    #[test]
    fn malformed_calls_are_refused() {
        for (path, body) in [
            ("/activity/list", r#"["wish"]"#),
            ("/activity/list", r#"{"kind":"loan"}"#),
            ("/activity/list", r#"{"kind":"wish","limit":100000}"#),
            ("/activity/change", r#"{"patronId":"7"}"#),
            (
                "/activity/change",
                r#"{"patronId":"0","change":{"kind":"removeWish","value":{"asin":"B000000001"}}}"#,
            ),
            ("/patrons/link", r#"{"externalId":"42","label":" "}"#),
            ("/patrons/linked", r#"{"externalId":""}"#),
            ("/patrons/redeem", r#"{"kind":"library"}"#),
            ("/patrons/redeem", r#"{"kind":"patron","code":"ABCD2345"}"#),
            ("/patrons/redeem", r#"{"kind":"library","code":"ABCD"}"#),
            ("/patrons/linked", r#"{"externalId":"4","extra":1}"#),
            ("/patrons/delete", "{}"),
        ] {
            assert!(
                parse_activity_call(path, body.as_bytes()).is_err(),
                "{path} {body}"
            );
        }
    }

    /// The longest review, every byte escaped, fits the body cap.
    #[test]
    fn the_longest_review_fits_the_body_cap() {
        let body = format!(
            r#"{{"patronId":"9007199254740991","change":{{"kind":"setReview","value":{{"book":{{"workId":"{}"}},"title":"{}","text":"{}"}}}}}}"#,
            "w".repeat(bookclerk_plugin_abi::MAX_ACTIVITY_ID_BYTES as usize),
            r"\u0009".repeat(200),
            r"\u0061".repeat(8192),
        );
        assert!(body.len() <= MAX_ACTIVITY_ROUTE_BODY_BYTES as usize);
        match parse_activity_call("/activity/change", body.as_bytes()).expect("fits") {
            ActivityCall::Change(edit) => {
                assert!(
                    matches!(edit.change, ActivityChange::SetReview(ref r) if r.text.len() == 8192)
                );
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn replies_encode() {
        assert_eq!(
            activity_reply_json(&ActivityReply::Linked(None)).expect("json"),
            br#"{"patronId":null}"#
        );
        assert_eq!(
            activity_reply_json(&ActivityReply::Done).expect("json"),
            b"{}"
        );
    }

    /// A grant without a binding reaches nothing.
    #[tokio::test]
    async fn a_call_needs_its_binding() {
        for call in [
            ActivityCall::List(ActivityQuery::default()),
            ActivityCall::Linked("42".into()),
        ] {
            let err = run_activity_call(&ActivityGrant::default(), call)
                .await
                .expect_err("nothing granted");
            assert_eq!(err.code, PluginErrorCode::Forbidden);
        }
    }
}
