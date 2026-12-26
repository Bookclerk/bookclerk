//! Cap'n Proto glue for the `Activity` and `Patrons` bindings the host
//! serves and a guest calls.
//!
//! Both sides apply the checks in [`crate::activity`] before anything
//! crosses the wire, so a guest cannot hand the host a malformed change, and
//! learns of a mistake without a round trip. Consent is not checked here:
//! the host's own implementation knows which scopes were approved.

use std::rc::Rc;
use std::sync::Arc;

use super::from_capnp;
use super::sockets_glue::{read_unit, write_unit};
use crate::activity::{
    check_activity_edit, check_activity_page, check_activity_query, check_external_id,
    check_patron_link, check_patron_list, check_patron_page, check_redeem_code,
};
use crate::generated::{
    read_activity_change_reply, read_activity_edit, read_activity_list_reply, read_activity_page,
    read_activity_query, read_patron_link_params, read_patron_link_url_reply,
    read_patron_linked_reply, read_patron_list_params, read_patron_list_reply,
    read_redeem_code_params, read_redeem_code_reply, write_activity_change_reply,
    write_activity_edit, write_activity_list_reply, write_activity_page, write_activity_query,
    write_patron_link_params, write_patron_link_url_reply, write_patron_linked_reply,
    write_patron_list_params, write_patron_list_reply, write_redeem_code_params,
    write_redeem_code_reply, ActivityChanged, ActivityEdit, ActivityPage, ActivityQuery,
    CodeRedeemed, PatronLinkParams, PatronLinkUrl, PatronLinked, PatronListParams, PatronPage,
    RedeemCodeParams, RoundTripFailure,
};
use crate::plugin_capnp::{activity as activity_capnp, patrons as patrons_capnp};
use crate::{Activity, Patrons, Result};

/// Host-side server for the [`Activity`] binding handed to a guest on
/// `Bindings.activity`.
pub(super) struct ActivityServer {
    /// Host implementation, which checks consent.
    pub(super) inner: Arc<dyn Activity>,
}

impl activity_capnp::Server for ActivityServer {
    async fn list(
        self: Rc<Self>,
        params: activity_capnp::ListParams,
        mut results: activity_capnp::ListResults,
    ) -> capnp::Result<()> {
        let query = read_activity_query(params.get()?.get_params()?)?;
        let outcome = match check_activity_query(&query) {
            Ok(checked) => self.inner.list(query.clone()).await.and_then(|page| {
                check_activity_page(&page, &checked, true)?;
                Ok(page)
            }),
            Err(err) => Err(err),
        };
        write_activity_list_reply(results.get().init_result(), &outcome)
    }

    async fn change(
        self: Rc<Self>,
        params: activity_capnp::ChangeParams,
        mut results: activity_capnp::ChangeResults,
    ) -> capnp::Result<()> {
        let edit = read_activity_edit(params.get()?.get_params()?)?;
        let outcome = match check_activity_edit(&edit) {
            Ok(_) => self.inner.change(edit).await,
            Err(err) => Err(err),
        };
        write_activity_change_reply(results.get().init_result(), &outcome)
    }
}

/// Guest-side client for the host [`Activity`] binding.
#[derive(Clone)]
pub struct ActivityClient {
    /// The host's `Activity` capability.
    client: activity_capnp::Client,
}

impl ActivityClient {
    /// Wraps an `Activity` capability client.
    #[must_use]
    pub fn new(client: activity_capnp::Client) -> Self {
        Self { client }
    }
}

#[async_trait::async_trait(?Send)]
impl Activity for ActivityClient {
    async fn list(&self, query: ActivityQuery) -> Result<ActivityPage> {
        check_activity_query(&query)?;
        let mut req = self.client.list_request();
        write_activity_query(req.get().init_params(), &query).map_err(from_capnp)?;
        let reply = req.send().promise.await.map_err(from_capnp)?;
        read_activity_list_reply(reply_result!(reply)).map_err(from_capnp)?
    }

    async fn change(&self, edit: ActivityEdit) -> Result<ActivityChanged> {
        check_activity_edit(&edit)?;
        let mut req = self.client.change_request();
        write_activity_edit(req.get().init_params(), &edit).map_err(from_capnp)?;
        let reply = req.send().promise.await.map_err(from_capnp)?;
        read_activity_change_reply(reply_result!(reply)).map_err(from_capnp)?
    }
}

/// Host-side server for the [`Patrons`] binding handed to a guest on
/// `Bindings.patrons`.
pub(super) struct PatronsServer {
    /// Host implementation, which checks consent.
    pub(super) inner: Arc<dyn Patrons>,
}

impl patrons_capnp::Server for PatronsServer {
    async fn list(
        self: Rc<Self>,
        params: patrons_capnp::ListParams,
        mut results: patrons_capnp::ListResults,
    ) -> capnp::Result<()> {
        let params = read_patron_list_params(params.get()?.get_params()?)?;
        let outcome = match check_patron_list(&params) {
            Ok((_, limit)) => self.inner.list(params).await.and_then(|page| {
                check_patron_page(&page, limit)?;
                Ok(page)
            }),
            Err(err) => Err(err),
        };
        write_patron_list_reply(results.get().init_result(), &outcome)
    }

    async fn link_url(
        self: Rc<Self>,
        params: patrons_capnp::LinkUrlParams,
        mut results: patrons_capnp::LinkUrlResults,
    ) -> capnp::Result<()> {
        let params = read_patron_link_params(params.get()?.get_params()?)?;
        let outcome = match check_patron_link(&params) {
            Ok(()) => self.inner.link_url(params).await,
            Err(err) => Err(err),
        };
        write_patron_link_url_reply(results.get().init_result(), &outcome)
    }

    async fn linked(
        self: Rc<Self>,
        params: patrons_capnp::LinkedParams,
        mut results: patrons_capnp::LinkedResults,
    ) -> capnp::Result<()> {
        let external_id = super::text_of(params.get()?.get_external_id()?);
        let outcome = match check_external_id(&external_id) {
            Ok(()) => self
                .inner
                .linked(external_id)
                .await
                .map(|patron_id| PatronLinked { patron_id }),
            Err(err) => Err(err),
        };
        write_patron_linked_reply(results.get().init_result(), &outcome)
    }

    async fn unlink(
        self: Rc<Self>,
        params: patrons_capnp::UnlinkParams,
        mut results: patrons_capnp::UnlinkResults,
    ) -> capnp::Result<()> {
        let external_id = super::text_of(params.get()?.get_external_id()?);
        let outcome = match check_external_id(&external_id) {
            Ok(()) => self.inner.unlink(external_id).await,
            Err(err) => Err(err),
        };
        write_unit(results.get().init_result(), outcome);
        Ok(())
    }

    async fn redeem_code(
        self: Rc<Self>,
        params: patrons_capnp::RedeemCodeParams,
        mut results: patrons_capnp::RedeemCodeResults,
    ) -> capnp::Result<()> {
        let params = read_redeem_code_params(params.get()?.get_params()?)?;
        let outcome = match check_redeem_code(&params) {
            Ok(_) => self
                .inner
                .redeem_code(params)
                .await
                .map(|patron_id| CodeRedeemed { patron_id }),
            Err(err) => Err(err),
        };
        write_redeem_code_reply(results.get().init_result(), &outcome)
    }
}

/// Guest-side client for the host [`Patrons`] binding.
#[derive(Clone)]
pub struct PatronsClient {
    /// The host's `Patrons` capability.
    client: patrons_capnp::Client,
}

impl PatronsClient {
    /// Wraps a `Patrons` capability client.
    #[must_use]
    pub fn new(client: patrons_capnp::Client) -> Self {
        Self { client }
    }
}

#[async_trait::async_trait(?Send)]
impl Patrons for PatronsClient {
    async fn list(&self, params: PatronListParams) -> Result<PatronPage> {
        check_patron_list(&params)?;
        let mut req = self.client.list_request();
        write_patron_list_params(req.get().init_params(), &params).map_err(from_capnp)?;
        let reply = req.send().promise.await.map_err(from_capnp)?;
        read_patron_list_reply(reply_result!(reply)).map_err(from_capnp)?
    }

    async fn link_url(&self, params: PatronLinkParams) -> Result<PatronLinkUrl> {
        check_patron_link(&params)?;
        let mut req = self.client.link_url_request();
        write_patron_link_params(req.get().init_params(), &params).map_err(from_capnp)?;
        let reply = req.send().promise.await.map_err(from_capnp)?;
        read_patron_link_url_reply(reply_result!(reply)).map_err(from_capnp)?
    }

    async fn linked(&self, external_id: String) -> Result<Option<String>> {
        check_external_id(&external_id)?;
        let mut req = self.client.linked_request();
        req.get().set_external_id(&external_id);
        let reply = req.send().promise.await.map_err(from_capnp)?;
        read_patron_linked_reply(reply_result!(reply))
            .map_err(from_capnp)?
            .map(|linked| linked.patron_id.filter(|id| !id.is_empty()))
    }

    async fn unlink(&self, external_id: String) -> Result<()> {
        check_external_id(&external_id)?;
        let mut req = self.client.unlink_request();
        req.get().set_external_id(&external_id);
        let reply = req.send().promise.await.map_err(from_capnp)?;
        read_unit(reply_result!(reply))
    }

    async fn redeem_code(&self, params: RedeemCodeParams) -> Result<Option<String>> {
        check_redeem_code(&params)?;
        let mut req = self.client.redeem_code_request();
        write_redeem_code_params(req.get().init_params(), &params).map_err(from_capnp)?;
        let reply = req.send().promise.await.map_err(from_capnp)?;
        read_redeem_code_reply(reply_result!(reply))
            .map_err(from_capnp)?
            .map(|redeemed| redeemed.patron_id.filter(|id| !id.is_empty()))
    }
}

/// Which Cap'n Proto struct [`roundtrip_activity_message`] decodes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActivityCodec {
    /// `ActivityEdit`, which the host decodes from a guest.
    Edit,
    /// `ActivityQuery`, which the host decodes from a guest.
    Query,
    /// `ActivityPage`, which a guest decodes from the host.
    Page,
    /// `PatronListParams`, which the host decodes from a guest.
    PatronList,
    /// `PatronLinkParams`, which the host decodes from a guest.
    PatronLink,
    /// `RedeemCodeParams`, which the host decodes from a guest.
    RedeemCode,
}

/// A value [`roundtrip_activity_message`] decoded.
#[derive(Debug, Clone, PartialEq)]
pub enum ActivityWireMessage {
    /// A decoded `ActivityEdit`.
    Edit(ActivityEdit),
    /// A decoded `ActivityQuery`.
    Query(ActivityQuery),
    /// A decoded `ActivityPage`.
    Page(ActivityPage),
    /// A decoded `PatronListParams`.
    PatronList(PatronListParams),
    /// A decoded `PatronLinkParams`.
    PatronLink(PatronLinkParams),
    /// A decoded `RedeemCodeParams`.
    RedeemCode(RedeemCodeParams),
}

/// Decodes the root of `$reader` with `$read`, writes it back with `$write`,
/// and checks that the bytes stay the same when that is repeated; evaluates
/// to the decoded value or a [`RoundTripFailure`]. Bytes, not values, are
/// compared because a rating can decode to NaN, which equals nothing.
macro_rules! roundtrip {
    ($reader:expr, $what:literal, $read:ident, $write:ident) => {{
        let codec_failure = |step: &str, err: &dyn std::fmt::Display| {
            RoundTripFailure::Codec(format!(concat!($what, " {} failed: {}"), step, err))
        };
        let encode = |value: &_| {
            let mut message = capnp::message::Builder::new_default();
            $write(message.init_root(), value)?;
            Ok::<_, capnp::Error>(capnp::serialize::write_message_to_words(&message))
        };
        let first = $read($reader.get_root()?)?;
        let bytes = encode(&first).map_err(|err| codec_failure("re-encode", &err))?;
        let again = capnp::serialize::read_message(
            &mut std::io::Cursor::new(&bytes),
            capnp::message::ReaderOptions::new(),
        )
        .and_then(|message| $read(message.get_root()?))
        .map_err(|err| codec_failure("re-decode", &err))?;
        if encode(&again).map_err(|err| codec_failure("re-encode", &err))? != bytes {
            return Err(RoundTripFailure::Codec(
                concat!("round trip changed the decoded ", $what).to_string(),
            ));
        }
        first
    }};
}

/// Decodes one unpacked message with the codec the RPC server and client
/// use, then checks that writing and reading it again changes nothing. The
/// `activity_rpc` fuzz target and its replay test drive this, so they reach
/// the decoder a peer's bytes do; the caller then applies the
/// [`crate::activity`] checks to the value.
///
/// # Arguments
///
/// * `codec` - Which struct the message holds.
/// * `bytes` - The message, as `capnp::serialize` writes it.
///
/// # Returns
///
/// The decoded value.
///
/// # Errors
///
/// [`RoundTripFailure::Rejected`] when the bytes do not decode;
/// [`RoundTripFailure::Codec`] when a decoded value does not survive `write`
/// then `read` intact.
pub fn roundtrip_activity_message(
    codec: ActivityCodec,
    bytes: &[u8],
) -> std::result::Result<ActivityWireMessage, RoundTripFailure> {
    let words = (bytes.len() / 8).saturating_add(16);
    let mut opts = capnp::message::ReaderOptions::new();
    opts.traversal_limit_in_words(Some(words));
    opts.nesting_limit(32);
    let reader = capnp::serialize::read_message(&mut std::io::Cursor::new(bytes), opts)?;
    Ok(match codec {
        ActivityCodec::Edit => ActivityWireMessage::Edit(roundtrip!(
            reader,
            "ActivityEdit",
            read_activity_edit,
            write_activity_edit
        )),
        ActivityCodec::Query => ActivityWireMessage::Query(roundtrip!(
            reader,
            "ActivityQuery",
            read_activity_query,
            write_activity_query
        )),
        ActivityCodec::Page => ActivityWireMessage::Page(roundtrip!(
            reader,
            "ActivityPage",
            read_activity_page,
            write_activity_page
        )),
        ActivityCodec::PatronList => ActivityWireMessage::PatronList(roundtrip!(
            reader,
            "PatronListParams",
            read_patron_list_params,
            write_patron_list_params
        )),
        ActivityCodec::PatronLink => ActivityWireMessage::PatronLink(roundtrip!(
            reader,
            "PatronLinkParams",
            read_patron_link_params,
            write_patron_link_params
        )),
        ActivityCodec::RedeemCode => ActivityWireMessage::RedeemCode(roundtrip!(
            reader,
            "RedeemCodeParams",
            read_redeem_code_params,
            write_redeem_code_params
        )),
    })
}

#[cfg(test)]
#[allow(clippy::missing_panics_doc, clippy::missing_errors_doc)]
#[path = "rpc_activity_tests.rs"]
mod tests;
