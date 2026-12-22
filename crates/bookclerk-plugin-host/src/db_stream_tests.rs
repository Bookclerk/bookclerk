//! Tests of a host stream's wide-frame charge: what is read before it is
//! held, and that a wait for it still ends.

// Test code: unwrap/expect and panics are fine here.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use bookclerk_plugin_abi::{
    DbCapabilities, DbColumn, DbRow, DbTiming, DbType, DbValue, ExecuteReply, ExecuteStream,
    ExecuteStreamLimits, StatementResult, DB_STREAM_WINDOW_BYTES,
};
use tokio::io::{AsyncRead, ReadBuf};

use super::DbStream;
use crate::vat_admission::{Ingress, StreamSlots, VatAdmission};

/// A flag that never rises.
static UNSET: AtomicBool = AtomicBool::new(false);

/// Bytes that counts how many of them have been read.
struct Counted {
    /// The bytes still to hand out.
    bytes: std::io::Cursor<Vec<u8>>,
    /// How many were handed out.
    read: Arc<AtomicUsize>,
}

impl AsyncRead for Counted {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let before = buf.filled().len();
        let polled = Pin::new(&mut self.bytes).poll_read(cx, buf);
        self.read
            .fetch_add(buf.filled().len() - before, Ordering::SeqCst);
        polled
    }
}

/// Stream slots on the library's share of `admission`.
async fn slots(admission: &VatAdmission) -> StreamSlots {
    admission
        .admit(
            Ingress::DbCall {
                binding: None,
                request_bytes: 64,
                streamed: true,
                deadline_unix_ms: 0,
                cancel: &UNSET,
            },
            &UNSET,
        )
        .await
        .expect("admitted")
        .take_stream_slots()
}

/// The limits a first-party adapter's stream is read under.
fn limits() -> ExecuteStreamLimits {
    ExecuteStreamLimits::from_capabilities(&DbCapabilities::advertised_sqlite())
}

/// A reply of one row holding `cells` values of 100 KiB, one frame wide.
fn wide_reply(cells: usize) -> ExecuteReply {
    let columns = (0..cells)
        .map(|i| DbColumn {
            name: format!("c{i}"),
            db_type: DbType::Text,
        })
        .collect();
    let row = DbRow {
        values: (0..cells)
            .map(|_| DbValue::Text("w".repeat(100 * 1024)))
            .collect(),
    };
    ExecuteReply {
        operation_id: "wide".into(),
        statements: vec![StatementResult::from_rows(columns, vec![row]).expect("rows")],
        timing: DbTiming::default(),
    }
}

/// A stream of `reply` on `admission`, its count of bytes read, and the
/// cancel flag it listens to.
async fn open(
    admission: &VatAdmission,
    reply: &ExecuteReply,
) -> (DbStream, Arc<AtomicUsize>, Arc<AtomicBool>) {
    let read = Arc::new(AtomicUsize::new(0));
    let cancel = Arc::new(AtomicBool::new(false));
    let source = Counted {
        bytes: std::io::Cursor::new(
            bookclerk_plugin_abi::encode_execute_stream(reply).expect("encode"),
        ),
        read: Arc::clone(&read),
    };
    let stream = DbStream::new(
        ExecuteStream::reader(Box::pin(source)),
        limits(),
        0,
        slots(admission).await,
        Arc::clone(&cancel),
        Arc::new(AtomicBool::new(false)),
    );
    (stream, read, cancel)
}

/// Slots holding the library's whole wide-frame share.
async fn hold_share(admission: &VatAdmission) -> StreamSlots {
    let mut held = slots(admission).await;
    let charge = held
        .widen(u64::MAX)
        .expect("charged")
        .await
        .expect("the share is free");
    held.hold(charge);
    held
}

#[tokio::test]
async fn a_wide_frame_is_pulled_only_once_its_charge_is_held() {
    let admission = VatAdmission::new();
    let held = hold_share(&admission).await;
    let reply = wide_reply(12);
    let (stream, read, _cancel) = open(&admission, &reply).await;
    let mut collected = Box::pin(stream.collect());
    assert!(
        tokio::time::timeout(Duration::from_millis(200), &mut collected)
            .await
            .is_err(),
        "the frame waits for the share"
    );
    let window = usize::try_from(DB_STREAM_WINDOW_BYTES).unwrap();
    let pulled = read.load(Ordering::SeqCst);
    assert!(
        pulled <= window,
        "{pulled} bytes read while the charge was not held"
    );
    drop(held);
    let got = tokio::time::timeout(Duration::from_secs(5), collected)
        .await
        .expect("the freed share lets the frame in")
        .expect("reply");
    assert_eq!(got.statements, reply.statements);
    assert!(admission.is_idle(), "a finished stream frees its charge");
}

#[tokio::test]
async fn a_cancelled_wait_for_a_wide_frame_ends() {
    let admission = VatAdmission::new();
    let _held = hold_share(&admission).await;
    let (stream, _read, cancel) = open(&admission, &wide_reply(12)).await;
    let mut collected = Box::pin(stream.collect());
    assert!(
        tokio::time::timeout(Duration::from_millis(50), &mut collected)
            .await
            .is_err()
    );
    cancel.store(true, Ordering::SeqCst);
    let err = tokio::time::timeout(Duration::from_secs(5), collected)
        .await
        .expect("the flag is read while waiting")
        .expect_err("cancelled");
    assert_eq!(
        crate::rpc_session::host_err_to_abi(err).code.to_string(),
        "cancelled"
    );
}

#[tokio::test]
async fn a_stopped_vat_answers_a_stream_waiting_for_its_wide_frame() {
    let admission = VatAdmission::new();
    let _held = hold_share(&admission).await;
    let (stream, _read, _cancel) = open(&admission, &wide_reply(12)).await;
    admission.close();
    let err = stream.collect().await.expect_err("the vat stopped");
    assert_eq!(
        crate::rpc_session::host_err_to_abi(err).code.to_string(),
        "unavailable"
    );
}
