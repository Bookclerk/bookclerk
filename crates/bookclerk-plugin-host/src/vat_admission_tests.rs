//! Tests of a vat's admission slots: bounds, classes, binding shares,
//! deadlines, cancellation, the fence and closing.

// Test code: unwrap/expect and panics are fine here.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::sync::atomic::AtomicBool;
use std::time::Duration;

use bookclerk_config::task::JoinSetExt;

use super::{
    binding_share, Admission, Ingress, StreamSlots, VatAdmission, VatStop, DB_CALL_LANES,
    DB_CALL_QUEUE, DB_HANDLE_END_LANES, DB_HANDLE_LANES, DB_HANDLE_QUEUE, DB_HANDLE_REQUEST_BYTES,
    DB_HELD_FRAME_COPIES, DB_REQUEST_BYTES, DB_STREAM_LANES, DB_VIEW_OPEN_LANES,
    DB_VIEW_OPEN_QUEUE, DB_WIDE_FRAME_BYTES, DB_WIDE_FRAME_COPIES, DB_WIDE_FRAME_MAX_CHARGE,
    VAT_CONTROL_SLOTS, VAT_LOOP_SLOTS,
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

/// Transaction endings have lanes of their own: batches holding every
/// handle lane never keep a commit or rollback waiting.
#[tokio::test]
async fn transaction_endings_get_in_while_handle_lanes_are_full() {
    let admission = VatAdmission::new();
    let mut held = Vec::new();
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
    for _ in 0..DB_HANDLE_END_LANES {
        held.push(admit_now(&admission, Ingress::HandleEnd).await);
    }
    assert!(still_waits(&admission, Ingress::HandleEnd).await);
    held.clear();
    assert!(admission.is_idle());
}

/// Waits until `count` callers sit in `lanes`' waiting room.
async fn until_waiting(lanes: &super::Lanes, count: usize) {
    tokio::time::timeout(Duration::from_secs(10), async {
        while lanes.waiting.load(std::sync::atomic::Ordering::SeqCst) < count {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("every waiter is counted");
}

#[tokio::test]
async fn a_full_room_of_view_opens_never_refuses_a_batch_on_an_open_view() {
    let admission = std::sync::Arc::new(VatAdmission::new());
    let mut held = Vec::new();
    for _ in 0..DB_VIEW_OPEN_LANES {
        held.push(admit_now(&admission, Ingress::ViewOpen).await);
    }
    // Fill the opens' waiting room (as opens would behind an open SQLite
    // view).
    let mut opens = tokio::task::JoinSet::new();
    for _ in 0..DB_VIEW_OPEN_QUEUE {
        let admission = std::sync::Arc::clone(&admission);
        opens.spawn_traced(async move {
            let _ = admission.admit(Ingress::ViewOpen, &UNSET).await;
        });
    }
    until_waiting(&admission.view_opens, DB_VIEW_OPEN_QUEUE).await;
    let err = admission
        .admit(Ingress::ViewOpen, &UNSET)
        .await
        .err()
        .expect("the opens' room is full");
    assert_eq!(code(err), "unavailable");
    // Every handle lane is still free to a batch.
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
    opens.abort_all();
    const { assert!(DB_HANDLE_QUEUE > DB_HANDLE_LANES) };
}

#[tokio::test]
async fn request_bytes_are_charged_on_entry_and_refused_when_they_do_not_fit() {
    let admission = std::sync::Arc::new(VatAdmission::new());
    // Every lane is taken by small calls, so the next calls wait.
    let mut held = Vec::new();
    for i in 0..DB_CALL_LANES {
        let name = format!("l{}", i % 2);
        held.push(admit_now(&admission, db_call(Some(&name))).await);
    }
    // Just under half the budget, so the small calls' bytes still leave
    // room for two of them.
    let big = DB_REQUEST_BYTES / 2 - 1024 * 1024;
    let first = {
        let admission = std::sync::Arc::clone(&admission);
        bookclerk_config::task::spawn(async move {
            drop(
                admission
                    .admit(call_with(Some("a"), big, false), &UNSET)
                    .await,
            );
        })
    };
    until_waiting(&admission.db, 1).await;
    // The waiting call already holds its bytes: one binding's share is three
    // quarters of the budget, so a second half-budget call there is refused
    // at once rather than left waiting uncharged.
    let err = admission
        .admit(call_with(Some("a"), big, false), &UNSET)
        .await
        .err()
        .expect("over the binding's byte share");
    assert_eq!(code(err), "unavailable");
    let second = {
        let admission = std::sync::Arc::clone(&admission);
        bookclerk_config::task::spawn(async move {
            drop(
                admission
                    .admit(call_with(Some("b"), big, false), &UNSET)
                    .await,
            );
        })
    };
    until_waiting(&admission.db, 2).await;
    // The whole budget is now held by waiting calls.
    let err = admission
        .admit(call_with(Some("c"), big, false), &UNSET)
        .await
        .err()
        .expect("over the vat's byte budget");
    assert_eq!(code(err), "unavailable");
    // A caller that gives up returns its bytes.
    first.abort();
    let _ = first.await;
    second.abort();
    let _ = second.await;
    drop(held);
    // Once the bytes are free a request of a binding's whole share fits,
    // and one past it is refused outright: it could never fit.
    drop(
        admit_now(
            &admission,
            call_with(None, binding_share(DB_REQUEST_BYTES), false),
        )
        .await,
    );
    let err = admission
        .admit(
            call_with(None, binding_share(DB_REQUEST_BYTES) + 1, false),
            &UNSET,
        )
        .await
        .err()
        .expect("larger than the binding's share");
    assert_eq!(code(err), "payload_too_large");
    let err = admission
        .admit(
            Ingress::Handle {
                request_bytes: DB_HANDLE_REQUEST_BYTES + 1,
                deadline_unix_ms: 0,
            },
            &UNSET,
        )
        .await
        .err()
        .expect("larger than the handles' budget");
    assert_eq!(code(err), "payload_too_large");
}

#[tokio::test]
async fn handle_batches_have_request_bytes_of_their_own() {
    let admission = VatAdmission::new();
    // Autocommit calls holding the whole autocommit budget leave the
    // handles' budget untouched.
    let _a = admit_now(
        &admission,
        call_with(Some("a"), DB_REQUEST_BYTES / 2, false),
    )
    .await;
    let _b = admit_now(
        &admission,
        call_with(Some("b"), DB_REQUEST_BYTES / 2, false),
    )
    .await;
    let batch = admit_now(
        &admission,
        Ingress::Handle {
            request_bytes: DB_HANDLE_REQUEST_BYTES,
            deadline_unix_ms: 0,
        },
    )
    .await;
    let err = admission
        .admit(
            Ingress::Handle {
                request_bytes: 64,
                deadline_unix_ms: 0,
            },
            &UNSET,
        )
        .await
        .err()
        .expect("the handles' budget is held");
    assert_eq!(code(err), "unavailable");
    drop(batch);
}

#[tokio::test]
async fn one_binding_never_takes_every_stream() {
    let admission = VatAdmission::new();
    let share = binding_share(DB_STREAM_LANES);
    assert!(share < DB_STREAM_LANES);
    let mut held = Vec::new();
    for _ in 0..share {
        held.push(admit_now(&admission, call_with(Some("a"), 64, true)).await);
    }
    assert!(still_waits(&admission, call_with(Some("a"), 64, true)).await);
    // Another binding's streamed call still runs.
    held.push(admit_now(&admission, call_with(Some("b"), 64, true)).await);
}

/// The slots of a stream opened on `binding`.
async fn open_stream(admission: &VatAdmission, binding: &str) -> StreamSlots {
    admit_now(admission, call_with(Some(binding), 64, true))
        .await
        .take_stream_slots()
}

/// Waits for `wait` and holds its charge, or panics.
async fn charge(slots: &mut StreamSlots, frame_len: u64) {
    let wait = slots.widen(frame_len).expect("a wide frame is charged");
    let held = tokio::time::timeout(Duration::from_secs(5), wait)
        .await
        .expect("the charge fits")
        .expect("open");
    slots.hold(held);
}

#[tokio::test]
async fn only_a_frame_wider_than_the_window_is_charged_and_once() {
    let admission = VatAdmission::new();
    let window = u64::from(bookclerk_plugin_abi::DB_STREAM_WINDOW_BYTES);
    let mut slots = open_stream(&admission, "a").await;
    assert!(slots.widen(window).is_none(), "the slot covers a window");
    charge(&mut slots, 4 * window).await;
    let left = admission.wide_frames.available_permits();
    assert_eq!(
        DB_WIDE_FRAME_BYTES - left,
        usize::try_from(4 * window).unwrap() * DB_WIDE_FRAME_COPIES
    );
    slots.settle();
    let kept = admission.wide_frames.available_permits();
    assert!(kept > left);
    assert!(slots.widen(window + 8).is_none(), "already covered");
    assert_eq!(admission.wide_frames.available_permits(), kept);
    // A wider one replaces the charge rather than adding to it.
    charge(&mut slots, 8 * window).await;
    assert_eq!(
        DB_WIDE_FRAME_BYTES - admission.wide_frames.available_permits(),
        usize::try_from(8 * window).unwrap() * DB_WIDE_FRAME_COPIES
    );
    drop(slots);
    assert!(admission.is_idle(), "a dropped stream frees its charge");
}

#[tokio::test]
async fn the_widest_frames_of_one_binding_wait_for_each_other_and_not_for_others() {
    let admission = VatAdmission::new();
    let limits = bookclerk_plugin_abi::ExecuteStreamLimits::from_capabilities(
        &bookclerk_plugin_abi::DbCapabilities::advertised_sqlite(),
    );
    // Past any budget too: a frame that costs more than one charge takes
    // that charge instead of being refused.
    for widest in [limits.raw_ceiling(), u64::MAX] {
        let mut first = open_stream(&admission, "a").await;
        charge(&mut first, widest).await;
        let mut second = open_stream(&admission, "a").await;
        let mut waiting = second.widen(widest).expect("charged");
        assert!(
            tokio::time::timeout(Duration::from_millis(100), &mut waiting)
                .await
                .is_err(),
            "two of the widest do not fit one binding's share"
        );
        let mut other = open_stream(&admission, "b").await;
        charge(&mut other, widest).await;
        drop(first);
        let held = tokio::time::timeout(Duration::from_secs(5), waiting)
            .await
            .expect("the freed share goes to the waiter")
            .expect("open");
        second.hold(held);
        drop((second, other));
        assert!(admission.is_idle());
    }
}

#[tokio::test]
async fn streams_that_have_their_wide_frame_leave_room_to_read_another() {
    let admission = VatAdmission::new();
    // The widest frame under the smallest streamed budget v2 admits.
    let widest = 18 * 1024 * 1024 + 256 * 1024;
    let mut outer = open_stream(&admission, "a").await;
    charge(&mut outer, widest).await;
    outer.settle();
    let mut middle = open_stream(&admission, "a").await;
    charge(&mut middle, widest).await;
    middle.settle();
    let mut inner = open_stream(&admission, "a").await;
    charge(&mut inner, widest).await;
    // The next wide row of a stream is charged like the first.
    drop(inner);
    charge(&mut outer, widest).await;
    outer.settle();
    drop((outer, middle));
    assert!(admission.is_idle(), "a lowered charge is freed whole");
}

/// The reader may still use the row before when the next wide frame's header
/// arrives, so that row stays charged until the reader asks for more.
#[tokio::test]
async fn a_row_stays_charged_until_its_reader_comes_back() {
    let admission = VatAdmission::new();
    let widest = 18 * 1024 * 1024;
    let mut slots = open_stream(&admission, "a").await;
    charge(&mut slots, widest).await;
    // The next header arrives with the end of the frame before.
    let mut waiting = slots.widen(widest).expect("charged again");
    assert_eq!(
        DB_WIDE_FRAME_BYTES - admission.wide_frames.available_permits(),
        usize::try_from(widest).unwrap() * DB_HELD_FRAME_COPIES,
        "the row before is still charged"
    );
    let mut other = open_stream(&admission, "a").await;
    charge(&mut other, u64::MAX).await;
    assert!(
        tokio::time::timeout(Duration::from_millis(50), &mut waiting)
            .await
            .is_err()
    );
    assert_eq!(
        DB_WIDE_FRAME_BYTES - admission.wide_frames.available_permits(),
        DB_WIDE_FRAME_MAX_CHARGE,
        "a stream that waits holds nothing"
    );
    drop(other);
    slots.hold(waiting.await.expect("open"));
    drop(slots);
    assert!(admission.is_idle());
}

#[tokio::test(start_paused = true)]
async fn a_wait_for_a_wide_frame_ends_when_its_holders_never_finish() {
    let admission = VatAdmission::new();
    let mut first = open_stream(&admission, "a").await;
    charge(&mut first, u64::MAX).await;
    let mut second = open_stream(&admission, "a").await;
    let err = second
        .widen(u64::MAX)
        .expect("charged")
        .await
        .err()
        .expect("nobody frees the share");
    assert_eq!(code(err), "unavailable");
}

#[tokio::test]
async fn closing_answers_a_stream_waiting_for_its_wide_frame() {
    let admission = VatAdmission::new();
    let mut first = open_stream(&admission, "a").await;
    charge(&mut first, u64::MAX).await;
    let mut second = open_stream(&admission, "a").await;
    let waiting = second.widen(u64::MAX).expect("charged");
    admission.close();
    let err = waiting.await.err().expect("closed");
    assert_eq!(code(err), "unavailable");
}

#[tokio::test]
async fn calls_waiting_for_a_stream_hold_no_lane() {
    let admission = std::sync::Arc::new(VatAdmission::new());
    let mut held = Vec::new();
    for i in 0..DB_STREAM_LANES {
        let name = format!("s{}", i % 2);
        held.push(admit_now(&admission, call_with(Some(&name), 64, true)).await);
    }
    // Two bindings queue more streamed calls than there are free lanes.
    let mut waiters = tokio::task::JoinSet::new();
    for i in 0..DB_CALL_LANES {
        let admission = std::sync::Arc::clone(&admission);
        let name = format!("s{}", i % 2);
        waiters.spawn_traced(async move {
            drop(
                admission
                    .admit(call_with(Some(&name), 64, true), &UNSET)
                    .await,
            );
        });
    }
    until_waiting(&admission.db, DB_CALL_LANES).await;
    // A third binding's plain call still gets a lane at once.
    drop(admit_now(&admission, db_call(Some("plain"))).await);
    // And so does a plain call on a binding with streams waiting.
    drop(admit_now(&admission, db_call(Some("s0"))).await);
    waiters.abort_all();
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
    let handle = Ingress::Handle {
        request_bytes: 64,
        deadline_unix_ms: 0,
    };
    for ingress in [
        Ingress::Control,
        db_call(Some("new")),
        Ingress::ViewOpen,
        handle,
    ] {
        let err = admission
            .admit(ingress, &UNSET)
            .await
            .err()
            .expect("closed");
        assert_eq!(code(err), "unavailable");
    }
}

/// A one-statement request with `sql` and a fixed set of parameters.
fn request_with_sql(sql: &str) -> bookclerk_plugin_abi::AdapterExecuteRequest {
    bookclerk_db_exec::stamp_adapter_execute(
        bookclerk_plugin_abi::ExecuteRequest {
            operation_id: "op".into(),
            request_hash: String::new(),
            statements: vec![bookclerk_plugin_abi::TypedDbStatement {
                sql: sql.into(),
                parameters: vec![
                    bookclerk_plugin_abi::DbValue::Text("x".repeat(1000)),
                    bookclerk_plugin_abi::DbValue::Bytes(vec![0; 500]),
                    bookclerk_plugin_abi::DbValue::Int64(1),
                ],
                kind: bookclerk_plugin_abi::DbPlanStatementKind::Select,
                max_rows: 0,
                result_selection: bookclerk_plugin_abi::DbResultSelection::Rows,
                parameter_sets: Vec::new(),
            }],
            deadline_unix_ms: 0,
        },
        &bookclerk_plugin_abi::SqlTypeEnv::default(),
    )
    .expect("stamp")
}

#[test]
fn request_bytes_count_sql_and_values() {
    let short = request_with_sql("SELECT ?");
    let long = request_with_sql(&format!("SELECT ? {}", " ".repeat(4096)));
    let short_bytes = super::request_bytes(&short);
    let long_bytes = super::request_bytes(&long);
    // Every byte of SQL text counts.
    let sql_delta = long.request.statements[0].sql.len() - short.request.statements[0].sql.len();
    assert!(sql_delta >= 4096, "{sql_delta}");
    assert_eq!(long_bytes - short_bytes, sql_delta);
    // And so does every byte of the parameters.
    let sql_and_values = short.request.statements[0].sql.len() + 1000 + 500;
    assert!(short_bytes >= sql_and_values, "{short_bytes}");
    assert!(short_bytes < sql_and_values + 200, "{short_bytes}");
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
