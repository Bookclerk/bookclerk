//! Round trips of the `ACTIVITY` and `PATRONS` bindings over local
//! capabilities.

use std::cell::RefCell;
use std::sync::Arc;

use super::*;
use crate::generated::{
    ActivityChange, ActivityEntry, ActivityKind, ActivityOutcome, BookRef, LinkCodeKind,
    PatronEntry, RatingEntry, RatingSet,
};
use crate::PluginErrorCode;

/// Host double that records what reached it.
#[derive(Default)]
struct Recording {
    /// Calls in arrival order.
    calls: RefCell<Vec<String>>,
    /// Entries each page holds, whatever was asked.
    entries: usize,
}

#[async_trait::async_trait(?Send)]
impl Activity for Recording {
    async fn list(&self, query: ActivityQuery) -> Result<ActivityPage> {
        self.calls
            .borrow_mut()
            .push(format!("list {:?} {:?}", query.kind, query.patron_id));
        Ok(ActivityPage {
            entries: vec![
                ActivityEntry::Rating(RatingEntry {
                    patron_id: Some("7".into()),
                    work_id: "w".into(),
                    overall: Some(4.5),
                    changed_at_unix_ms: 9,
                    ..RatingEntry::default()
                });
                self.entries
            ],
            cursor: Some("next".into()),
        })
    }

    async fn change(&self, edit: ActivityEdit) -> Result<ActivityChanged> {
        self.calls
            .borrow_mut()
            .push(format!("change {}", edit.patron_id));
        Ok(ActivityChanged {
            outcome: ActivityOutcome::Unchanged,
        })
    }
}

#[async_trait::async_trait(?Send)]
impl Patrons for Recording {
    async fn list(&self, _params: PatronListParams) -> Result<PatronPage> {
        Ok(PatronPage {
            patrons: vec![
                PatronEntry {
                    patron_id: "7".into(),
                    name: "Robin".into(),
                };
                self.entries
            ],
            cursor: None,
        })
    }

    async fn link_url(&self, params: PatronLinkParams) -> Result<PatronLinkUrl> {
        self.calls
            .borrow_mut()
            .push(format!("link {}", params.label));
        Ok(PatronLinkUrl {
            url: "https://library.example/link/x".into(),
            expires_at_unix_ms: 5,
        })
    }

    async fn linked(&self, external_id: String) -> Result<Option<String>> {
        Ok((external_id == "known").then(|| "7".into()))
    }

    async fn unlink(&self, external_id: String) -> Result<()> {
        self.calls
            .borrow_mut()
            .push(format!("unlink {external_id}"));
        Ok(())
    }

    async fn redeem_code(&self, params: RedeemCodeParams) -> Result<Option<String>> {
        match params.code.as_deref() {
            Some("0000-0000") => Err(crate::PluginError::not_found("no such link code")),
            _ => Ok((params.kind == LinkCodeKind::Patron).then(|| "7".into())),
        }
    }
}

fn rate(patron: &str, overall: f64) -> ActivityEdit {
    ActivityEdit {
        patron_id: patron.into(),
        change: ActivityChange::SetRating(RatingSet {
            book: BookRef {
                work_id: Some("w".into()),
                ..BookRef::default()
            },
            overall: Some(overall),
            ..RatingSet::default()
        }),
    }
}

fn query(limit: u32) -> ActivityQuery {
    ActivityQuery {
        kind: ActivityKind::Rating,
        limit: Some(limit),
        ..ActivityQuery::default()
    }
}

#[tokio::test(flavor = "current_thread")]
async fn guest_calls_reach_the_host_binding() {
    let host = Arc::new(Recording {
        entries: 1,
        ..Recording::default()
    });
    let activity = ActivityClient::new(capnp_rpc::new_client(ActivityServer {
        inner: Arc::clone(&host) as Arc<dyn Activity>,
    }));
    let patrons = PatronsClient::new(capnp_rpc::new_client(PatronsServer {
        inner: Arc::clone(&host) as Arc<dyn Patrons>,
    }));
    let page = activity.list(query(1)).await.expect("list");
    assert_eq!(page.cursor.as_deref(), Some("next"));
    assert!(matches!(
        &page.entries[..],
        [ActivityEntry::Rating(rating)] if rating.overall == Some(4.5)
    ));
    let changed = activity.change(rate("7", 3.5)).await.expect("change");
    assert_eq!(changed.outcome, ActivityOutcome::Unchanged);
    let page = patrons
        .list(PatronListParams::default())
        .await
        .expect("patrons");
    assert_eq!(page.patrons[0].name, "Robin");
    let link = PatronLinkParams {
        external_id: "1".into(),
        label: "robin".into(),
    };
    assert_eq!(
        patrons
            .link_url(link)
            .await
            .expect("link")
            .expires_at_unix_ms,
        5
    );
    assert_eq!(
        patrons
            .linked("known".into())
            .await
            .expect("linked")
            .as_deref(),
        Some("7")
    );
    assert_eq!(patrons.linked("other".into()).await.expect("linked"), None);
    patrons.unlink("1".into()).await.expect("unlink");
    let patrons_code = |code: &str| RedeemCodeParams {
        code: Some(code.into()),
        external_id: Some("1".into()),
        label: Some("robin".into()),
        ..RedeemCodeParams::default()
    };
    let redeemed = patrons.redeem_code(patrons_code("abcd 2345")).await;
    assert_eq!(redeemed.expect("used").as_deref(), Some("7"));
    let gone = patrons.redeem_code(patrons_code("0000-0000")).await;
    assert_eq!(gone.expect_err("no code").code, PluginErrorCode::NotFound);
    let library = RedeemCodeParams {
        kind: LinkCodeKind::Library,
        code: Some("ABCD2345".into()),
        ..RedeemCodeParams::default()
    };
    assert_eq!(patrons.redeem_code(library).await.expect("used"), None);
    assert_eq!(
        *host.calls.borrow(),
        ["list Rating None", "change 7", "link robin", "unlink 1"]
    );
}

#[tokio::test(flavor = "current_thread")]
async fn the_host_server_refuses_what_the_checks_refuse() {
    let host = Arc::new(Recording {
        entries: 2,
        ..Recording::default()
    });
    // A raw capability skips the guest-side checks, so only the server's
    // own apply.
    let raw: activity_capnp::Client = capnp_rpc::new_client(ActivityServer {
        inner: Arc::clone(&host) as Arc<dyn Activity>,
    });
    let mut req = raw.change_request();
    write_activity_edit(req.get().init_params(), &rate("7", 4.2)).expect("write");
    let reply = req.send().promise.await.expect("reply");
    let refused = read_activity_change_reply(reply.get().unwrap().get_result().unwrap())
        .expect("decodes")
        .expect_err("refused");
    assert_eq!(refused.code, PluginErrorCode::InvalidParams);
    assert!(host.calls.borrow().is_empty());

    let raw: patrons_capnp::Client = capnp_rpc::new_client(PatronsServer {
        inner: Arc::clone(&host) as Arc<dyn Patrons>,
    });
    let mut req = raw.unlink_request();
    req.get().set_external_id("a\nb");
    let reply = req.send().promise.await.expect("reply");
    let refused = read_unit(reply.get().unwrap().get_result().unwrap()).expect_err("refused");
    assert_eq!(refused.code, PluginErrorCode::InvalidParams);
    assert!(host.calls.borrow().is_empty());
}

#[tokio::test(flavor = "current_thread")]
async fn a_page_over_its_limit_never_leaves_the_host() {
    let host = Arc::new(Recording {
        entries: 2,
        ..Recording::default()
    });
    let activity = ActivityClient::new(capnp_rpc::new_client(ActivityServer { inner: host }));
    let err = activity.list(query(1)).await.expect_err("too many entries");
    assert_eq!(err.code, PluginErrorCode::Internal);
}

#[test]
fn messages_survive_a_round_trip() {
    let bytes = |write: &dyn Fn(&mut capnp::message::Builder<capnp::message::HeapAllocator>)| {
        let mut message = capnp::message::Builder::new_default();
        write(&mut message);
        capnp::serialize::write_message_to_words(&message)
    };
    let edit = rate("7", f64::NAN);
    let wire = bytes(&|m| write_activity_edit(m.init_root(), &edit).expect("write"));
    let ActivityWireMessage::Edit(read) =
        roundtrip_activity_message(ActivityCodec::Edit, &wire).expect("round trip")
    else {
        panic!("an edit");
    };
    assert_eq!(read.patron_id, "7");
    let wire = bytes(&|m| write_activity_query(m.init_root(), &query(3)).expect("write"));
    assert_eq!(
        roundtrip_activity_message(ActivityCodec::Query, &wire).expect("round trip"),
        ActivityWireMessage::Query(query(3))
    );
    let redeem = RedeemCodeParams {
        code_hash: Some("h".repeat(43)),
        ..RedeemCodeParams::default()
    };
    let wire = bytes(&|m| write_redeem_code_params(m.init_root(), &redeem).expect("write"));
    assert_eq!(
        roundtrip_activity_message(ActivityCodec::RedeemCode, &wire).expect("round trip"),
        ActivityWireMessage::RedeemCode(redeem)
    );
    assert!(matches!(
        roundtrip_activity_message(ActivityCodec::Page, b"junk"),
        Err(RoundTripFailure::Rejected(_))
    ));
}
