//! The table of node sessions this shared node holds: each node's live,
//! welcomed connection and those still in the handshake, with a way to ask
//! them to close ([`close_node_sessions`]). The node socket in the daemon
//! registers and promotes connections here; the node queue closes a revoked
//! node's sessions.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex};

use bookclerk_node_proto::CLOSE_SUPERSEDED;
use tokio::sync::watch;

/// One live, authenticated host connection.
#[doc(hidden)]
pub struct SessionSlot {
    /// Distinguishes this connection from a later one for the same node.
    pub serial: u64,
    /// Asks the connection to close with a code.
    pub close: watch::Sender<Option<u16>>,
}

/// Host connections on this shared node, by node id.
#[derive(Default)]
#[doc(hidden)]
pub struct SessionTable {
    /// The live connection of each node: it has been welcomed.
    pub live: HashMap<String, SessionSlot>,
    /// Connections still finishing the handshake. They receive
    /// `node.revoked` wakes but do not replace the live connection until
    /// they are welcomed, so a reconnect that fails late leaves it up.
    pub pending: HashMap<String, Vec<SessionSlot>>,
}

/// Host connections on this shared node.
static SESSIONS: LazyLock<Mutex<SessionTable>> =
    LazyLock::new(|| Mutex::new(SessionTable::default()));

/// Serial for the next registered connection.
static NEXT_SERIAL: AtomicU64 = AtomicU64::new(1);

/// The session table, recovering from a poisoned lock (entries stay
/// consistent: each operation is a single insert, move, or remove).
#[doc(hidden)]
pub fn sessions() -> std::sync::MutexGuard<'static, SessionTable> {
    SESSIONS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Asks every connection of `node_id` on this node, live or still in the
/// handshake, to close with `code`. Called for `node.revoked` wakes.
pub fn close_node_sessions(node_id: &str, code: u16) {
    let table = sessions();
    let live = table.live.get(node_id).into_iter();
    let pending = table.pending.get(node_id).into_iter().flatten();
    for slot in live.chain(pending) {
        let _ = slot.close.send(Some(code));
    }
}

/// True while connection `serial` is still the live connection of
/// `node_id`: not replaced by a newer one, and not ended (a replacement
/// that ended too leaves no live slot, and that is not this connection).
#[doc(hidden)]
pub fn is_live_session(node_id: &str, serial: u64) -> bool {
    sessions()
        .live
        .get(node_id)
        .is_some_and(|slot| slot.serial == serial)
}

/// Makes a new connection of `node_id` its live one, as a welcomed
/// reconnect does, and returns its serial; [`unregister`] it when done.
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub fn go_live_for_test(node_id: &str) -> u64 {
    let (serial, _close) = register_pending(node_id);
    assert!(promote(node_id, serial));
    serial
}

/// Removes connection `serial` of `node_id` from the session table.
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub fn unregister_for_test(node_id: &str, serial: u64) {
    unregister(node_id, serial);
}

/// True while this shared node holds a live connection of `node_id`.
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub fn node_session_live(node_id: &str) -> bool {
    sessions().live.contains_key(node_id)
}

/// Registers a connection that is still in the handshake. It does not
/// replace the node's live connection; see [`promote`].
#[doc(hidden)]
pub fn register_pending(node_id: &str) -> (u64, watch::Receiver<Option<u16>>) {
    let serial = NEXT_SERIAL.fetch_add(1, Ordering::Relaxed);
    let (close, receiver) = watch::channel(None);
    sessions()
        .pending
        .entry(node_id.to_string())
        .or_default()
        .push(SessionSlot { serial, close });
    (serial, receiver)
}

/// Makes a welcomed connection the node's live one; an older live
/// connection is asked to close with [`CLOSE_SUPERSEDED`]. Returns `false`,
/// leaving the live connection alone, when the pending slot is gone or
/// already holds a close request (a revoke that landed during the
/// handshake): a revoked connection never supersedes, so the live one keeps
/// the revoke code it was sent.
#[doc(hidden)]
pub fn promote(node_id: &str, serial: u64) -> bool {
    let mut table = sessions();
    let Some(slot) = take_pending(&mut table, node_id, serial) else {
        return false;
    };
    if slot.close.borrow().is_some() {
        return false;
    }
    if let Some(previous) = table.live.insert(node_id.to_string(), slot) {
        let _ = previous.close.send(Some(CLOSE_SUPERSEDED));
    }
    true
}

/// Removes and returns the pending slot `serial` of `node_id`.
#[doc(hidden)]
pub fn take_pending(table: &mut SessionTable, node_id: &str, serial: u64) -> Option<SessionSlot> {
    let slots = table.pending.get_mut(node_id)?;
    let index = slots.iter().position(|slot| slot.serial == serial)?;
    let slot = slots.swap_remove(index);
    if slots.is_empty() {
        table.pending.remove(node_id);
    }
    Some(slot)
}

/// Removes a connection's slot, pending or live, unless a newer connection
/// replaced it. Returns `true` when the live slot was this connection's.
pub fn unregister(node_id: &str, serial: u64) -> bool {
    let mut table = sessions();
    if take_pending(&mut table, node_id, serial).is_some() {
        return false;
    }
    if table
        .live
        .get(node_id)
        .is_some_and(|slot| slot.serial == serial)
    {
        table.live.remove(node_id);
        return true;
    }
    false
}
