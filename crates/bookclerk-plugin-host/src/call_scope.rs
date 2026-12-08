//! Which guest call a plugin process's output belongs to.
//!
//! A plugin writes its logs to stderr, and a pipe carries no request id, so
//! the host files each line by timing instead: the vat registers every call
//! it starts on the guest (a [`CallGuard`] lives as long as the call), and
//! the stderr reader asks [`CallScope::route`] where a line goes. With one
//! call in flight, or none but one that ended a moment ago, the line goes
//! under that call's span and so into the trace of the work that made the
//! call. With several calls in flight the line cannot be told apart; it
//! stays in the process's own trace and names every candidate.
//!
//! See `docs/server/diagnostics.md` ("Plugin calls and their output").

use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

/// How long after its last call ended a line still belongs to it.
///
/// Stderr reaches the host through a pipe and a reader task, so a line the
/// guest wrote just before it answered can arrive after the answer did.
pub(crate) const OUTPUT_GRACE: Duration = Duration::from_millis(250);

/// The calls a plugin process is serving, shared by its vat (which starts
/// them) and its stderr readers (which file lines under them).
///
/// Cheap to clone; every clone sees the same calls.
#[derive(Clone, Default)]
pub(crate) struct CallScope {
    /// The calls in flight and the last one that ended.
    state: Arc<Mutex<ScopeState>>,
}

/// What a [`CallScope`] knows at one moment.
#[derive(Default)]
struct ScopeState {
    /// Calls registered and not yet ended; dead entries are pruned on drop.
    in_flight: Vec<Weak<CallEntry>>,
    /// The call that ended last, and when it ended.
    ///
    /// Holding the span keeps it open, and a span's recorded end is when
    /// its last handle goes, so [`release_after_grace`] lets it go once
    /// [`OUTPUT_GRACE`] has passed: the call's telemetry then ends with
    /// the call rather than with whichever call ends next.
    last_ended: Option<(tracing::Span, Instant)>,
    /// Counts calls that ended, so a release lets go only the call it was
    /// started for and never a later one.
    ended: u64,
}

/// The calls in flight and the last one that ended, copied out of a
/// [`ScopeState`] (see [`CallScope::snapshot`]).
type Snapshot = (Vec<Arc<CallEntry>>, Option<(tracing::Span, Instant)>);

/// One registered call; dropping the last [`CallGuard`] for it ends it.
struct CallEntry {
    /// The span of the call (`plugin.call`), in the caller's trace.
    span: tracing::Span,
    /// The scope to report the end to.
    scope: Weak<Mutex<ScopeState>>,
}

impl Drop for CallEntry {
    fn drop(&mut self) {
        let Some(scope) = self.scope.upgrade() else {
            return;
        };
        let Ok(mut state) = scope.lock() else {
            return;
        };
        // This entry's strong count is already zero, so it is pruned too.
        state.in_flight.retain(|entry| entry.strong_count() > 0);
        state.last_ended = Some((self.span.clone(), Instant::now()));
        state.ended = state.ended.wrapping_add(1);
        let ended = state.ended;
        drop(state);
        release_after_grace(&self.scope, ended);
    }
}

/// Lets go of the last ended call's span once [`OUTPUT_GRACE`] has passed,
/// unless another call ended since.
///
/// Off a Tokio runtime (unit tests) nothing is scheduled, and the span is
/// held until the next call ends, as it was before.
///
/// # Arguments
///
/// * `scope` - The scope the call ended in.
/// * `ended` - The scope's end count when this call ended.
fn release_after_grace(scope: &Weak<Mutex<ScopeState>>, ended: u64) {
    let Ok(runtime) = tokio::runtime::Handle::try_current() else {
        return;
    };
    let scope = scope.clone();
    drop(bookclerk_config::task::spawn_on(&runtime, async move {
        tokio::time::sleep(OUTPUT_GRACE + Duration::from_millis(1)).await;
        let Some(scope) = scope.upgrade() else {
            return;
        };
        let released = {
            let Ok(mut state) = scope.lock() else {
                return;
            };
            if state.ended != ended {
                return;
            }
            state.last_ended.take()
        };
        // The span closes here, outside the lock.
        drop(released);
    }));
}

/// Keeps one call registered in its [`CallScope`] while any clone lives.
///
/// Clone it into a task that finishes the call off the vat's loop (a
/// database call on its lane) so the call stays in flight until that task
/// ends.
#[derive(Clone)]
pub(crate) struct CallGuard {
    /// Shared with the scope's weak list; the last drop ends the call.
    _entry: Arc<CallEntry>,
}

/// Where one line of plugin output goes.
#[derive(Debug)]
pub(crate) enum Route {
    /// Under this call's span: it is the only call in flight, or the one
    /// that ended within [`OUTPUT_GRACE`] with none in flight since.
    Call(tracing::Span),
    /// In the process's own trace: several calls were in flight, and these
    /// are their trace ids (32 lowercase hex digits each).
    Ambiguous(Vec<String>),
    /// In the process's own trace: no call was in flight or just ended.
    Process,
}

impl CallScope {
    /// Registers a call that runs in `span` until the returned guard (and
    /// every clone of it) is dropped.
    ///
    /// # Arguments
    ///
    /// * `span` - The call's span, a child of the caller's.
    ///
    /// # Returns
    ///
    /// The guard that keeps the call in flight.
    pub(crate) fn begin(&self, span: tracing::Span) -> CallGuard {
        let entry = Arc::new(CallEntry {
            span,
            scope: Arc::downgrade(&self.state),
        });
        if let Ok(mut state) = self.state.lock() {
            state.in_flight.push(Arc::downgrade(&entry));
        }
        CallGuard { _entry: entry }
    }

    /// Where a line read now goes.
    ///
    /// # Returns
    ///
    /// The [`Route`] for a line that arrived at this moment.
    pub(crate) fn route(&self) -> Route {
        self.route_at(Instant::now())
    }

    /// The span of the only call in flight, if exactly one is.
    ///
    /// Unlike [`Self::route`] this has no grace period: it answers what the
    /// guest is doing now, for host work the guest asks for mid-call.
    ///
    /// # Returns
    ///
    /// The call's span, or `None` with no call or several in flight.
    pub(crate) fn current_span(&self) -> Option<tracing::Span> {
        let (live, _) = self.snapshot()?;
        match live.as_slice() {
            [only] => Some(only.span.clone()),
            _ => None,
        }
    }

    /// The calls in flight and the last one that ended, read under the lock
    /// and returned after it is released.
    ///
    /// Upgrading a call's weak entry makes the caller an owner: if the vat
    /// drops the call's last guard meanwhile, the caller's copy is the one
    /// whose drop ends the call, and [`CallEntry`]'s drop takes the lock.
    /// Returning the copies after the guard is gone keeps that drop from
    /// running under the lock it needs.
    ///
    /// # Returns
    ///
    /// The live calls and the last ended one, or `None` if the lock is
    /// poisoned.
    fn snapshot(&self) -> Option<Snapshot> {
        let state = self.state.lock().ok()?;
        let live = state.in_flight.iter().filter_map(Weak::upgrade).collect();
        let last_ended = state.last_ended.clone();
        drop(state);
        Some((live, last_ended))
    }

    /// [`Self::route`] for a line read at `now`.
    fn route_at(&self, now: Instant) -> Route {
        let Some((live, last_ended)) = self.snapshot() else {
            return Route::Process;
        };
        match live.as_slice() {
            [] => match &last_ended {
                Some((span, ended)) if now.saturating_duration_since(*ended) <= OUTPUT_GRACE => {
                    Route::Call(span.clone())
                }
                _ => Route::Process,
            },
            [only] => Route::Call(only.span.clone()),
            several => Route::Ambiguous(
                several
                    .iter()
                    .filter_map(|entry| {
                        bookclerk_config::trace_context::traceparent_of(&entry.span)
                            .map(|parent| parent.trace_id_hex())
                    })
                    .collect(),
            ),
        }
    }
}

/// Polls a session's RPC system inside the span of the guest call in
/// flight, so host work the guest asks for mid-call (a database statement,
/// a fetch, an event it publishes) lands in the caller's trace.
///
/// The span is entered only for the length of one poll, never across an
/// `.await`. With no call or several in flight it uses `fallback` (the
/// vat's own span).
pub(crate) struct InCurrentCall<F> {
    /// The RPC system future.
    inner: std::pin::Pin<Box<F>>,
    /// The session's calls.
    calls: CallScope,
    /// The span to poll in when no single call is in flight.
    fallback: tracing::Span,
}

impl<F> InCurrentCall<F> {
    /// Wraps `inner`, polling it in the current call's span.
    ///
    /// # Arguments
    ///
    /// * `inner` - The future to poll (the session's RPC system).
    /// * `calls` - The session's calls.
    /// * `fallback` - The span to poll in when no single call is in flight.
    ///
    /// # Returns
    ///
    /// The wrapping future.
    pub(crate) fn new(inner: F, calls: CallScope, fallback: tracing::Span) -> Self {
        Self {
            inner: Box::pin(inner),
            calls,
            fallback,
        }
    }
}

impl<F: std::future::Future> std::future::Future for InCurrentCall<F> {
    type Output = F::Output;

    fn poll(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Self::Output> {
        let span = self
            .calls
            .current_span()
            .unwrap_or_else(|| self.fallback.clone());
        let _entered = span.enter();
        self.inner.as_mut().poll(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A span with a name the assertions can tell apart.
    fn named(name: &'static str) -> tracing::Span {
        tracing::info_span!("call", name)
    }

    /// No call means the process's own trace; one call takes the line.
    #[test]
    fn one_call_in_flight_takes_the_line() {
        let scope = CallScope::default();
        assert!(matches!(scope.route(), Route::Process));
        let guard = scope.begin(named("a"));
        assert!(matches!(scope.route(), Route::Call(_)));
        drop(guard);
    }

    /// A line just after its call ended still belongs to it; a late one
    /// does not.
    #[test]
    fn a_line_shortly_after_the_call_still_belongs_to_it() {
        let scope = CallScope::default();
        drop(scope.begin(named("a")));
        let now = Instant::now();
        assert!(matches!(scope.route_at(now), Route::Call(_)));
        let late = now + OUTPUT_GRACE + Duration::from_millis(1);
        assert!(matches!(scope.route_at(late), Route::Process));
    }

    /// Two calls at once leave the line in the process's trace, and a clone
    /// of a guard keeps its call in flight until the clone is dropped.
    #[test]
    fn overlapping_calls_are_ambiguous_until_one_ends() {
        let scope = CallScope::default();
        let first = scope.begin(named("a"));
        let second = scope.begin(named("b"));
        assert!(matches!(scope.route(), Route::Ambiguous(_)));
        let kept = first.clone();
        drop(first);
        assert!(matches!(scope.route(), Route::Ambiguous(_)));
        drop(kept);
        assert!(matches!(scope.route(), Route::Call(_)));
        drop(second);
    }

    /// A reader that holds the last copy of a call's entry can drop it
    /// without deadlocking: the copy outlives the lock it was read under.
    #[test]
    fn a_reader_holding_the_last_copy_of_a_call_can_drop_it() {
        let scope = CallScope::default();
        let guard = scope.begin(named("a"));
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let reader = scope.clone();
        let (live, _) = reader.snapshot().unwrap();
        drop(guard);
        bookclerk_config::task::thread(move || {
            drop(live);
            let routed = matches!(reader.route(), Route::Call(_));
            let _ = done_tx.send(routed);
        });
        let routed = done_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("dropping the last copy of a call deadlocked");
        assert!(routed, "the call that just ended still takes the line");
    }

    /// Only a single call in flight is current; an ended one is not.
    #[test]
    fn the_current_span_is_the_only_call_in_flight() {
        let scope = CallScope::default();
        assert!(scope.current_span().is_none());
        let first = scope.begin(named("a"));
        assert!(scope.current_span().is_some());
        let second = scope.begin(named("b"));
        assert!(scope.current_span().is_none());
        drop((first, second));
        assert!(scope.current_span().is_none());
    }

    /// On a runtime, the ended call's span is let go once the grace has
    /// passed, so its recorded end is the call's; a later call's span is
    /// not let go by an earlier call's release.
    #[tokio::test(start_paused = true)]
    async fn an_ended_call_is_let_go_after_the_grace() {
        let scope = CallScope::default();
        drop(scope.begin(named("a")));
        tokio::time::sleep(OUTPUT_GRACE / 2).await;
        drop(scope.begin(named("b")));
        tokio::time::sleep(OUTPUT_GRACE / 2 + Duration::from_millis(2)).await;
        assert!(
            scope.snapshot().unwrap().1.is_some(),
            "the first call's release let go of the second call"
        );
        tokio::time::sleep(OUTPUT_GRACE).await;
        assert!(scope.snapshot().unwrap().1.is_none());
        assert!(matches!(scope.route(), Route::Process));
    }
}
