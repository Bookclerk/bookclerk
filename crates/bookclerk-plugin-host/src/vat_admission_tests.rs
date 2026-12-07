//! Tests of a vat's admission slots: bounds, classes, binding shares,
//! deadlines, cancellation, the fence and closing.

// Test code: unwrap/expect and panics are fine here.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::sync::atomic::AtomicBool;
use std::time::Duration;

use bookclerk_config::task::JoinSetExt;

use super::{
    binding_share, Admission, Ingress, VatAdmission, VatStop, DB_CALL_LANES, DB_CALL_QUEUE,
    DB_HANDLE_LANES, DB_HANDLE_QUEUE, DB_STREAM_LANES, DB_VIEW_OPEN_LANES, VAT_CONTROL_SLOTS,
    VAT_LOOP_SLOTS,
};

/// A flag that never rises.
static UNSET: AtomicBool = AtomicBool::new(false);

/// An autocommit call on `binding` with no deadline.
fn db_call(binding: Option<&str>) -> Ingress<'_> {
    call_with(binding, 64, false)
}

/// An autocommit call on `binding` carrying `request_bytes`, streamed or
/// not, with no deadline.
fn call_with(binding: Option<&str>, request_bytes: usize, streamed: bool) -> Ingress<'_> {
    Ingress::DbCall {
        binding,
        request_bytes,
        streamed,
        deadline_unix_ms: 0,
        cancel: &UNSET,
    }
}

/// Now in Unix milliseconds.
fn now_ms() -> u64 {
    u64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_millis(),
    )
    .expect("ms")
}

/// Admits `ingress` at once or panics.
async fn admit_now(admission: &VatAdmission, ingress: Ingress<'_>) -> Admission {
    tokio::time::timeout(Duration::from_secs(5), admission.admit(ingress, &UNSET))
        .await
        .expect("a free slot admits at once")
        .expect("admitted")
}

/// Whether admitting `ingress` still waits after a short while.
async fn still_waits(admission: &VatAdmission, ingress: Ingress<'_>) -> bool {
    tokio::time::timeout(Duration::from_millis(100), admission.admit(ingress, &UNSET))
        .await
        .is_err()
}

/// The wire code of a refused admission.
fn code(err: crate::PluginError) -> String {
    crate::rpc_session::host_err_to_abi(err).code.to_string()
}

#[tokio::test]
async fn one_binding_never_takes_every_lane() {
    let admission = VatAdmission::new();
    let share = binding_share(DB_CALL_LANES);
    assert!(share < DB_CALL_LANES);
    let mut held = Vec::new();
    for _ in 0..share {
        held.push(admit_now(&admission, db_call(Some("busy"))).await);
    }
    assert!(
        still_waits(&admission, db_call(Some("busy"))).await,
        "the busy binding is held at its share"
    );
    // The library and another binding still get lanes.
    held.push(admit_now(&admission, db_call(None)).await);
    held.push(admit_now(&admission, db_call(Some("quiet"))).await);
}

#[tokio::test]
async fn every_lane_taken_makes_new_calls_wait_and_a_freed_lane_admits_one() {
    let admission = VatAdmission::new();
    let share = binding_share(DB_CALL_LANES);
    let mut held = Vec::new();
    for _ in 0..share {
        held.push(admit_now(&admission, db_call(None)).await);
    }
    for _ in share..DB_CALL_LANES {
        held.push(admit_now(&admission, db_call(Some("other"))).await);
    }
    assert!(still_waits(&admission, db_call(Some("third"))).await);
    held.pop();
    drop(admit_now(&admission, db_call(Some("third"))).await);
}

#[tokio::test]
async fn a_full_waiting_room_refuses_at_once_and_a_dropped_waiter_frees_its_place() {
    let admission = std::sync::Arc::new(VatAdmission::new());
    // Take every lane so later calls wait.
    let mut held = Vec::new();
    for i in 0..DB_CALL_LANES {
        let name = format!("b{}", i % 2);
        held.push(admit_now(&admission, db_call(Some(&name))).await);
    }
    // Fill the waiting room from several bindings (each is held at its share).
    let names: Vec<String> = (0..4).map(|i| format!("w{i}")).collect();
    let mut waiters = tokio::task::JoinSet::new();
    for i in 0..DB_CALL_QUEUE {
        let admission = std::sync::Arc::clone(&admission);
        let name = names[i % names.len()].clone();
        waiters.spawn_traced(async move {
            let _ = admission.admit(db_call(Some(&name)), &UNSET).await;
        });
    }
    // Let every waiter enter the room.
    tokio::time::timeout(Duration::from_secs(10), async {
        while admission
            .db
            .waiting
            .load(std::sync::atomic::Ordering::SeqCst)
            < DB_CALL_QUEUE
        {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("every waiter is counted");
    let refused = tokio::time::timeout(
        Duration::from_secs(1),
        admission.admit(db_call(Some("late")), &UNSET),
    )
    .await
    .expect("a full room answers at once");
    assert_eq!(code(refused.err().expect("refused")), "unavailable");
    // A caller that gives up leaves the room at once.
    waiters.abort_all();
    while waiters.join_next().await.is_some() {}
    assert_eq!(
        admission
            .db
            .waiting
            .load(std::sync::atomic::Ordering::SeqCst),
        0
    );
    assert!(still_waits(&admission, db_call(Some("late"))).await);
}

#[tokio::test]
async fn one_binding_never_fills_the_waiting_room() {
    let admission = std::sync::Arc::new(VatAdmission::new());
    let mut held = Vec::new();
    for _ in 0..binding_share(DB_CALL_LANES) {
        held.push(admit_now(&admission, db_call(Some("busy"))).await);
    }
    let mut waiters = tokio::task::JoinSet::new();
    for _ in 0..binding_share(DB_CALL_QUEUE) {
        let admission = std::sync::Arc::clone(&admission);
        waiters.spawn_traced(async move {
            let _ = admission.admit(db_call(Some("busy")), &UNSET).await;
        });
    }
    tokio::time::timeout(Duration::from_secs(10), async {
        while admission
            .db
            .waiting
            .load(std::sync::atomic::Ordering::SeqCst)
            < binding_share(DB_CALL_QUEUE)
        {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("every waiter is counted");
    let refused = admission
        .admit(db_call(Some("busy")), &UNSET)
        .await
        .err()
        .expect("the busy binding's room is full");
    assert_eq!(code(refused), "unavailable");
    // Another binding still gets a lane at once.
    drop(admit_now(&admission, db_call(Some("quiet"))).await);
    waiters.abort_all();
}

#[tokio::test]
async fn the_wait_for_a_lane_counts_against_the_deadline() {
    let admission = VatAdmission::new();
    let mut held = Vec::new();
    for _ in 0..binding_share(DB_CALL_LANES) {
        held.push(admit_now(&admission, db_call(None)).await);
    }
    let started = std::time::Instant::now();
    let err = admission
        .admit(
            Ingress::DbCall {
                binding: None,
                request_bytes: 64,
                streamed: false,
                deadline_unix_ms: now_ms() + 150,
                cancel: &UNSET,
            },
            &UNSET,
        )
        .await
        .err()
        .expect("no lane before the deadline");
    assert_eq!(code(err), "deadline_exceeded");
    assert!(started.elapsed() < Duration::from_secs(5));
    // A deadline already gone is refused even with a free lane.
    let err = admission
        .admit(
            Ingress::DbCall {
                binding: Some("free"),
                request_bytes: 64,
                streamed: false,
                deadline_unix_ms: now_ms() - 1,
                cancel: &UNSET,
            },
            &UNSET,
        )
        .await
        .err()
        .expect("expired");
    assert_eq!(code(err), "deadline_exceeded");
}

#[tokio::test]
async fn cancel_and_fence_end_the_wait() {
    let admission = std::sync::Arc::new(VatAdmission::new());
    let mut held = Vec::new();
    for _ in 0..binding_share(DB_CALL_LANES) {
        held.push(admit_now(&admission, db_call(None)).await);
    }
    let cancel = std::sync::Arc::new(AtomicBool::new(false));
    let waiting = {
        let admission = std::sync::Arc::clone(&admission);
        let cancel = std::sync::Arc::clone(&cancel);
        bookclerk_config::task::spawn(async move {
            admission
                .admit(
                    Ingress::DbCall {
                        binding: None,
                        request_bytes: 64,
                        streamed: false,
                        deadline_unix_ms: 0,
                        cancel: &cancel,
                    },
                    &UNSET,
                )
                .await
                .err()
                .map(code)
        })
    };
    tokio::time::sleep(Duration::from_millis(50)).await;
    cancel.store(true, std::sync::atomic::Ordering::SeqCst);
    let out = tokio::time::timeout(Duration::from_secs(5), waiting)
        .await
        .expect("cancel ends the wait")
        .expect("task");
    assert_eq!(out.as_deref(), Some("cancelled"));

    let fence = std::sync::Arc::new(AtomicBool::new(false));
    let fenced = {
        let admission = std::sync::Arc::clone(&admission);
        let fence = std::sync::Arc::clone(&fence);
        bookclerk_config::task::spawn(async move {
            admission.admit(db_call(None), &fence).await.is_err()
        })
    };
    tokio::time::sleep(Duration::from_millis(50)).await;
    fence.store(true, std::sync::atomic::Ordering::SeqCst);
    assert!(tokio::time::timeout(Duration::from_secs(5), fenced)
        .await
        .expect("the fence ends the wait")
        .expect("task"));
}

#[tokio::test]
async fn control_slots_stay_free_while_every_other_class_is_full() {
    let admission = VatAdmission::new();
    let mut held = Vec::new();
    for _ in 0..VAT_LOOP_SLOTS {
        held.push(admit_now(&admission, Ingress::Loop).await);
    }
    for i in 0..DB_CALL_LANES {
        let name = format!("b{}", i % 2);
        held.push(admit_now(&admission, db_call(Some(&name))).await);
    }
    for _ in 0..DB_HANDLE_LANES {
        held.push(
            admit_now(
                &admission,
                Ingress::Handle {
                    request_bytes: 64,
                    deadline_unix_ms: 0,
                },
            )
            .await,
        );
    }
    for _ in 0..DB_VIEW_OPEN_LANES {
        held.push(admit_now(&admission, Ingress::ViewOpen).await);
    }
    assert!(still_waits(&admission, Ingress::Loop).await);
    assert!(still_waits(&admission, Ingress::ViewOpen).await);
    for _ in 0..VAT_CONTROL_SLOTS {
        held.push(admit_now(&admission, Ingress::Control).await);
    }
    assert!(still_waits(&admission, Ingress::Control).await);
}

#[tokio::test]
async fn waiting_view_opens_never_hold_up_a_batch_on_an_open_view() {
    let admission = std::sync::Arc::new(VatAdmission::new());
    let mut held = Vec::new();
    for _ in 0..DB_VIEW_OPEN_LANES {
        held.push(admit_now(&admission, Ingress::ViewOpen).await);
    }
    // More opens wait (as they would behind an open SQLite view).
    let mut opens = tokio::task::JoinSet::new();
    for _ in 0..DB_HANDLE_LANES {
        let admission = std::sync::Arc::clone(&admission);
        opens.spawn_traced(async move {
            let _ = admission.admit(Ingress::ViewOpen, &UNSET).await;
        });
    }
    drop(
        admit_now(
            &admission,
            Ingress::Handle {
                request_bytes: 64,
                deadline_unix_ms: 0,
            },
        )
        .await,
    );
    opens.abort_all();
    const { assert!(DB_HANDLE_QUEUE > DB_HANDLE_LANES) };
}

#[tokio::test]
async fn request_bytes_bound_what_holds_lanes() {
    let admission = VatAdmission::new();
    let big = super::DB_REQUEST_BYTES / 2;
    let first = admit_now(&admission, call_with(Some("a"), big, false)).await;
    // One binding's share of bytes is three quarters of the budget.
    assert!(still_waits(&admission, call_with(Some("a"), big, false)).await);
    let second = admit_now(&admission, call_with(Some("b"), big, false)).await;
    // The whole budget is now held.
    assert!(still_waits(&admission, call_with(Some("c"), big, false)).await);
    // A request larger than the budget is still admitted once it is free.
    drop((first, second));
    let _huge = admit_now(&admission, call_with(None, usize::MAX, false)).await;
}

#[tokio::test]
async fn streamed_calls_have_a_cap_of_their_own() {
    let admission = VatAdmission::new();
    let mut held = Vec::new();
    for i in 0..DB_STREAM_LANES {
        let name = format!("s{}", i % 2);
        held.push(admit_now(&admission, call_with(Some(&name), 64, true)).await);
    }
    assert!(still_waits(&admission, call_with(Some("s9"), 64, true)).await);
    // A plain call still gets a lane.
    drop(admit_now(&admission, db_call(Some("plain"))).await);
}

#[tokio::test]
async fn closing_answers_every_waiter_and_refuses_new_calls() {
    let admission = std::sync::Arc::new(VatAdmission::new());
    let mut held = Vec::new();
    for _ in 0..VAT_LOOP_SLOTS {
        held.push(admit_now(&admission, Ingress::Loop).await);
    }
    let waiter = {
        let admission = std::sync::Arc::clone(&admission);
        bookclerk_config::task::spawn(async move {
            admission.admit(Ingress::Loop, &UNSET).await.err().map(code)
        })
    };
    tokio::time::sleep(Duration::from_millis(50)).await;
    admission.close();
    let out = tokio::time::timeout(Duration::from_secs(5), waiter)
        .await
        .expect("closing answers the waiter")
        .expect("task");
    assert_eq!(out.as_deref(), Some("unavailable"));
    for ingress in [Ingress::Control, db_call(Some("new")), Ingress::ViewOpen] {
        let err = admission
            .admit(ingress, &UNSET)
            .await
            .err()
            .expect("closed");
        assert_eq!(code(err), "unavailable");
    }
}

#[test]
fn request_bytes_count_sql_and_values() {
    let request = bookclerk_db_exec::stamp_adapter_execute(
        bookclerk_plugin_abi::ExecuteRequest {
            operation_id: "op".into(),
            request_hash: String::new(),
            statements: vec![bookclerk_plugin_abi::TypedDbStatement {
                sql: "SELECT ?".into(),
                parameters: vec![
                    bookclerk_plugin_abi::DbValue::Text("x".repeat(1000)),
                    bookclerk_plugin_abi::DbValue::Bytes(vec![0; 500]),
                    bookclerk_plugin_abi::DbValue::Int64(1),
                ],
                kind: bookclerk_plugin_abi::DbPlanStatementKind::Select,
                max_rows: 0,
                result_selection: bookclerk_plugin_abi::DbResultSelection::Rows,
            }],
            deadline_unix_ms: 0,
        },
        &bookclerk_plugin_abi::SqlTypeEnv::default(),
    )
    .expect("stamp");
    let bytes = super::request_bytes(&request);
    assert!(bytes >= 1508, "{bytes}");
    assert!(bytes < 1700, "{bytes}");
}

#[tokio::test]
async fn a_stop_is_seen_by_every_waiter_and_after_the_fact() {
    let stop = std::sync::Arc::new(VatStop::default());
    let first = {
        let stop = std::sync::Arc::clone(&stop);
        bookclerk_config::task::spawn(async move { stop.requested().await })
    };
    let second = {
        let stop = std::sync::Arc::clone(&stop);
        bookclerk_config::task::spawn(async move { stop.requested().await })
    };
    tokio::time::sleep(Duration::from_millis(20)).await;
    stop.request();
    stop.request();
    tokio::time::timeout(Duration::from_secs(5), async {
        first.await.expect("first");
        second.await.expect("second");
    })
    .await
    .expect("every waiter wakes");
    tokio::time::timeout(Duration::from_secs(1), stop.requested())
        .await
        .expect("a later wait returns at once");
}
