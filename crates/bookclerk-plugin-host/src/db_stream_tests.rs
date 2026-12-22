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
use crate::vat_admission::{
    Ingress, StreamSlots, VatAdmission, DB_BINDING_WIDE_FRAME_BYTES, DB_WIDE_FRAME_COPIES,
    DB_WIDE_FRAME_MAX_CHARGE,
};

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
    wide_rows(cells, 1)
}

/// A reply of `rows` rows like the one of [`wide_reply`], a frame each.
fn wide_rows(cells: usize, rows: usize) -> ExecuteReply {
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
        statements: vec![StatementResult::from_rows(columns, vec![row; rows]).expect("rows")],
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

/// Slots of two streams that hold the library's whole wide-frame share.
async fn hold_share(admission: &VatAdmission) -> Vec<StreamSlots> {
    let rest = (DB_BINDING_WIDE_FRAME_BYTES - DB_WIDE_FRAME_MAX_CHARGE) / DB_WIDE_FRAME_COPIES;
    let mut all = Vec::new();
    for len in [u64::MAX, u64::try_from(rest).unwrap()] {
        let mut held = slots(admission).await;
        let charge = held
            .widen(len)
            .expect("charged")
            .await
            .expect("the share is free");
        held.hold(charge);
        all.push(held);
    }
    all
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

/// A plugin may read one stream of large rows inside its loop over another:
/// the outer one, stopped between its rows, keeps too little to block it.
#[tokio::test]
async fn a_stream_read_inside_the_loop_over_another_is_not_blocked() {
    let admission = VatAdmission::new();
    // About 17 MiB a row, so two charges for reading one do not fit. The
    // outer stream reads its second row's header with the end of the first.
    let reply = wide_rows(175, 2);
    let (outer, _, _) = open(&admission, &reply).await;
    let mut outer = outer.frames();
    loop {
        match outer.next().await.expect("a row").expect("frame") {
            bookclerk_plugin_abi::ExecuteStreamFrame::Rows(_) => break,
            _ => continue,
        }
    }
    let (inner, _, _) = open(&admission, &reply).await;
    let got = tokio::time::timeout(Duration::from_secs(20), inner.collect())
        .await
        .expect("the inner stream runs while the outer one holds a row")
        .expect("reply");
    assert_eq!(got.statements, reply.statements);
    drop(outer);
    assert!(admission.is_idle());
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
