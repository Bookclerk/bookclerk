//! Task and thread spawning that keeps log lines inside their trace.
//!
//! A `tracing` span is current only on the thread and task that entered it,
//! so a task started with `tokio::spawn` (or a thread with
//! `std::thread::spawn`) begins outside every span: its log lines carry no
//! trace or span id, even when the work belongs to a web request. Host
//! crates spawn through this module instead, and their `clippy.toml`
//! disallows the bare calls.
//!
//! Two kinds of spawn:
//!
//! - [`spawn`], [`spawn_blocking`], [`spawn_thread`], [`spawn_on`] and
//!   [`JoinSetExt`] run work that belongs to the caller inside the caller's
//!   current span, so its lines join the caller's trace.
//! - [`spawn_detached`] and [`spawn_thread_detached`] start long-lived work
//!   (a background loop, a connection, a child process's output reader)
//!   outside the caller's span, so hours of its lines are not filed under
//!   whichever request or startup step happened to start it. That work opens
//!   a root span ([`root_span!`](crate::root_span)) for each unit it handles.
//!
//! [`boxed`] starts nothing: it keeps a large awaited future out of its
//! caller's stack frame.

use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll};

use tokio::runtime::Handle;
use tokio::task::{AbortHandle, JoinHandle, JoinSet};
use tracing::Instrument as _;

/// Boxes the future `make` builds, building it in a stack frame of its own.
///
/// `Box::pin(call(..))` written inside an async function leaves room for the
/// whole unboxed future in that function's frame in a debug build, for as long
/// as the function runs, and so does a plain `call(..).await`. A function that
/// awaits many large futures (one per message kind, say), or several such
/// functions nested, can need most of a 2 MiB thread stack that way. Here that
/// room goes when this returns.
///
/// # Arguments
///
/// * `make` - Builds the future; called once, at once.
///
/// # Returns
///
/// The future on the heap, not yet polled.
#[inline(never)]
pub fn boxed<F: Future>(make: impl FnOnce() -> F) -> Pin<Box<F>> {
    Box::pin(make())
}

/// Spawns `future` on the current Tokio runtime inside the caller's current
/// span.
///
/// # Arguments
///
/// * `future` - Work that belongs to the caller.
///
/// # Returns
///
/// The task's join handle.
///
/// # Panics
///
/// Panics when called outside a Tokio runtime, as `tokio::spawn` does.
#[allow(clippy::disallowed_methods)] // The sanctioned wrapper.
#[track_caller]
pub fn spawn<F>(future: F) -> JoinHandle<F::Output>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    tokio::spawn(carried(future.in_current_span()))
}

/// Spawns `future` on `handle`'s runtime inside the caller's current span.
///
/// # Arguments
///
/// * `handle` - The runtime to run on.
/// * `future` - Work that belongs to the caller.
///
/// # Returns
///
/// The task's join handle.
#[allow(clippy::disallowed_methods)] // The sanctioned wrapper.
#[track_caller]
pub fn spawn_on<F>(handle: &Handle, future: F) -> JoinHandle<F::Output>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    handle.spawn(carried(future.in_current_span()))
}

/// Spawns long-lived `future` on the current Tokio runtime outside every
/// span, whatever span the caller is in.
///
/// Use it for a loop, connection or reader that outlives the step that
/// starts it, and open a [`root_span!`](crate::root_span) for each unit of
/// work inside it.
///
/// # Arguments
///
/// * `future` - Long-lived work.
///
/// # Returns
///
/// The task's join handle.
///
/// # Panics
///
/// Panics when called outside a Tokio runtime, as `tokio::spawn` does.
#[allow(clippy::disallowed_methods)] // The sanctioned wrapper.
#[track_caller]
pub fn spawn_detached<F>(future: F) -> JoinHandle<F::Output>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    tokio::spawn(Carried {
        background: false,
        ..carried(future.instrument(tracing::Span::none()))
    })
}

/// Spawns `!Send` `future` on the current `LocalSet` inside the caller's
/// current span.
///
/// # Arguments
///
/// * `future` - Work that belongs to the caller.
///
/// # Returns
///
/// The task's join handle.
///
/// # Panics
///
/// Panics when called outside a `LocalSet`, as
/// `tokio::task::spawn_local` does.
#[allow(clippy::disallowed_methods)] // The sanctioned wrapper.
#[track_caller]
pub fn spawn_local<F>(future: F) -> JoinHandle<F::Output>
where
    F: Future + 'static,
    F::Output: 'static,
{
    tokio::task::spawn_local(carried(future.in_current_span()))
}

/// Starts a background service: long-lived work, detached from the
/// caller's span (see [`spawn_detached`]), that runs inside a `service`
/// root span of its own so every line it writes carries ids even between
/// units of work. Each unit (a pass, a job, a delivery) should still open a
/// root span of its own, such as [`pass_span`], so units are told apart.
///
/// # Arguments
///
/// * `service` - The service's name, recorded on its span
///   (`scheduler.scan`, `event_worker.dispatcher`).
/// * `future` - The service's loop.
///
/// # Returns
///
/// The task's join handle.
///
/// # Panics
///
/// Panics when called outside a Tokio runtime, as `tokio::spawn` does.
#[track_caller]
pub fn spawn_service<F>(service: &'static str, future: F) -> JoinHandle<F::Output>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    spawn_detached(future.instrument(crate::root_span!("service", service)))
}

/// The root span of one pass of a background service: a new trace whose
/// lines name the service. A pass that fails calls [`fail_pass`] inside
/// it; one that records nothing ended ok.
///
/// # Arguments
///
/// * `service` - The service's name, as given to [`spawn_service`].
///
/// # Returns
///
/// The span, not yet entered.
#[must_use]
pub fn pass_span(service: &'static str) -> tracing::Span {
    crate::root_span!("service.pass", service, outcome = tracing::field::Empty)
}

/// Marks the current [`pass_span`] as failed: its unit of work ends with
/// `outcome = "exception"` (see [`crate::invocation::Outcome`]) in reports
/// and metrics. Outside a pass span it records nothing.
pub fn fail_pass() {
    tracing::Span::current().record("outcome", crate::invocation::Outcome::Exception.as_str());
}

/// Runs blocking `work` on Tokio's blocking pool inside the caller's
/// current span.
///
/// # Arguments
///
/// * `work` - Blocking work that belongs to the caller.
///
/// # Returns
///
/// The task's join handle.
///
/// # Panics
///
/// Panics when called outside a Tokio runtime, as
/// `tokio::task::spawn_blocking` does.
#[allow(clippy::disallowed_methods)] // The sanctioned wrapper.
#[track_caller]
pub fn spawn_blocking<F, R>(work: F) -> JoinHandle<R>
where
    F: FnOnce() -> R + Send + 'static,
    R: Send + 'static,
{
    tokio::task::spawn_blocking(in_caller(work))
}

/// Wraps `work` so that, on another thread, it runs inside the caller's
/// current span and logs to the caller's subscriber.
///
/// A thread starts with only the process-wide subscriber; carrying the
/// caller's keeps lines from a scoped subscriber (an embedded host, a
/// test) on the same sink as the span they belong to.
///
/// # Arguments
///
/// * `work` - Work that belongs to the caller.
///
/// # Returns
///
/// A closure that runs `work` in the caller's span and subscriber.
fn in_caller<F, R>(work: F) -> impl FnOnce() -> R + Send + 'static
where
    F: FnOnce() -> R + Send + 'static,
    R: Send + 'static,
{
    let span = tracing::Span::current();
    let dispatch = caller_dispatch();
    move || in_dispatch(dispatch.as_ref(), || span.in_scope(work))
}

/// The caller's subscriber, or `None` while no subscriber has ever been set.
///
/// Installing even an empty default would mark a subscriber as set, which
/// turns off `tracing`'s fallback to the `log` crate for the whole process.
///
/// # Returns
///
/// The dispatcher to carry onto another thread, if there is one.
fn caller_dispatch() -> Option<tracing::Dispatch> {
    tracing::dispatcher::has_been_set().then(|| tracing::dispatcher::get_default(Clone::clone))
}

/// Runs `work` with `dispatch` as the thread's default subscriber, or as
/// is when there is none to carry.
///
/// # Arguments
///
/// * `dispatch` - The subscriber from [`caller_dispatch`].
/// * `work` - The work to run.
///
/// # Returns
///
/// What `work` returns.
fn in_dispatch<R>(dispatch: Option<&tracing::Dispatch>, work: impl FnOnce() -> R) -> R {
    match dispatch {
        Some(dispatch) => tracing::dispatcher::with_default(dispatch, work),
        None => work(),
    }
}

/// A future polled with the subscriber that was current when it was made,
/// and as background work when it was made by such work
/// ([`crate::foreground::background`]).
///
/// A task may be polled on any worker thread, and a worker's default
/// subscriber is not the caller's when the caller set a scoped one (an
/// embedded host, a test); carrying it keeps the task's lines on the same
/// sink as the span they belong to.
struct Carried<F> {
    /// The caller's subscriber, from [`caller_dispatch`].
    dispatch: Option<tracing::Dispatch>,
    /// Whether the caller was background work.
    background: bool,
    /// The wrapped future, boxed so `Carried` is `Unpin`.
    inner: Pin<Box<F>>,
}

impl<F: Future> Future for Carried<F> {
    type Output = F::Output;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<F::Output> {
        let this = &mut *self;
        let inner = &mut this.inner;
        in_dispatch(this.dispatch.as_ref(), || {
            if this.background {
                crate::foreground::in_background(|| inner.as_mut().poll(cx))
            } else {
                inner.as_mut().poll(cx)
            }
        })
    }
}

/// Wraps `future` so it is polled with the caller's subscriber, and as
/// background work when the caller is.
///
/// # Arguments
///
/// * `future` - The task's future.
///
/// # Returns
///
/// The future, carrying the caller's subscriber.
fn carried<F: Future>(future: F) -> Carried<F> {
    Carried {
        dispatch: caller_dispatch(),
        background: crate::foreground::is_background(),
        inner: Box::pin(future),
    }
}

/// Starts an OS thread from `builder` that runs `work` inside the caller's
/// current span.
///
/// # Arguments
///
/// * `builder` - The thread's name and stack size.
/// * `work` - Work that belongs to the caller.
///
/// # Returns
///
/// The thread's join handle.
///
/// # Errors
///
/// Returns the OS error when the thread cannot be created.
#[allow(clippy::disallowed_methods)] // The sanctioned wrapper.
pub fn spawn_thread<F, T>(
    builder: std::thread::Builder,
    work: F,
) -> std::io::Result<std::thread::JoinHandle<T>>
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    builder.spawn(in_caller(work))
}

/// Starts an unnamed OS thread that runs `work` inside the caller's current
/// span, as `std::thread::spawn` does.
///
/// # Arguments
///
/// * `work` - Work that belongs to the caller.
///
/// # Returns
///
/// The thread's join handle.
///
/// # Panics
///
/// Panics when the OS cannot create the thread, as `std::thread::spawn`
/// does.
#[allow(clippy::disallowed_methods)] // The sanctioned wrapper.
pub fn thread<F, T>(work: F) -> std::thread::JoinHandle<T>
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    std::thread::spawn(in_caller(work))
}

/// Starts a long-lived OS thread from `builder` outside every span, logging
/// to the caller's subscriber; see
/// [`spawn_detached`].
///
/// # Arguments
///
/// * `builder` - The thread's name and stack size.
/// * `work` - Long-lived work, which opens its own root spans.
///
/// # Returns
///
/// The thread's join handle.
///
/// # Errors
///
/// Returns the OS error when the thread cannot be created.
#[allow(clippy::disallowed_methods)] // The sanctioned wrapper.
pub fn spawn_thread_detached<F, T>(
    builder: std::thread::Builder,
    work: F,
) -> std::io::Result<std::thread::JoinHandle<T>>
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    let dispatch = caller_dispatch();
    builder.spawn(move || in_dispatch(dispatch.as_ref(), work))
}

/// [`JoinSet`] spawns that keep the caller's current span, as [`spawn`]
/// and [`spawn_blocking`] do.
pub trait JoinSetExt<T> {
    /// Spawns `future` into the set inside the caller's current span.
    ///
    /// # Arguments
    ///
    /// * `future` - Work that belongs to the caller.
    ///
    /// # Returns
    ///
    /// The task's abort handle.
    fn spawn_traced<F>(&mut self, future: F) -> AbortHandle
    where
        F: Future<Output = T> + Send + 'static;

    /// Runs blocking `work` in the set inside the caller's current span.
    ///
    /// # Arguments
    ///
    /// * `work` - Blocking work that belongs to the caller.
    ///
    /// # Returns
    ///
    /// The task's abort handle.
    fn spawn_blocking_traced<F>(&mut self, work: F) -> AbortHandle
    where
        F: FnOnce() -> T + Send + 'static;
}

impl<T: Send + 'static> JoinSetExt<T> for JoinSet<T> {
    #[allow(clippy::disallowed_methods)] // The sanctioned wrapper.
    #[track_caller]
    fn spawn_traced<F>(&mut self, future: F) -> AbortHandle
    where
        F: Future<Output = T> + Send + 'static,
    {
        self.spawn(carried(future.in_current_span()))
    }

    #[allow(clippy::disallowed_methods)] // The sanctioned wrapper.
    #[track_caller]
    fn spawn_blocking_traced<F>(&mut self, work: F) -> AbortHandle
    where
        F: FnOnce() -> T + Send + 'static,
    {
        self.spawn_blocking(in_caller(work))
    }
}

/// Opens the root span of one unit of background work: a job, an event
/// delivery, a scheduler pass. The span has no parent, so it starts a new
/// trace whatever span is current, and its target is the calling module's.
///
/// Takes the same arguments as `tracing::info_span!` after the level.
///
/// # Examples
///
/// ```
/// use tracing::Instrument as _;
///
/// # async fn scan() {}
/// # async fn demo() {
/// scan()
///     .instrument(bookclerk_config::root_span!("scheduler.scan", accounts = 2))
///     .await;
/// # }
/// ```
#[macro_export]
macro_rules! root_span {
    (target: $target:expr, $($fields:tt)*) => {
        ::tracing::info_span!(target: $target, parent: ::tracing::Span::none(), $($fields)*)
    };
    ($($fields:tt)*) => {
        ::tracing::info_span!(parent: ::tracing::Span::none(), $($fields)*)
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::trace_context::{ids_in_scope, otel_layer, trace_id_layer};
    use std::sync::{Arc, Mutex};
    use tracing_subscriber::layer::{Context, SubscriberExt as _};
    use tracing_subscriber::registry::LookupSpan;
    use tracing_subscriber::Layer;

    /// Each recorded event's message and its trace id, when it has one.
    type Seen = Arc<Mutex<Vec<(String, Option<String>)>>>;

    /// Records every event's message and trace id.
    struct Capture(Seen);

    impl<S> Layer<S> for Capture
    where
        S: tracing::Subscriber + for<'a> LookupSpan<'a>,
    {
        fn on_event(&self, event: &tracing::Event<'_>, ctx: Context<'_, S>) {
            #[derive(Default)]
            struct Message(String);
            impl tracing::field::Visit for Message {
                fn record_debug(
                    &mut self,
                    field: &tracing::field::Field,
                    value: &dyn std::fmt::Debug,
                ) {
                    if field.name() == "message" {
                        self.0 = format!("{value:?}");
                    }
                }
            }
            let mut message = Message::default();
            event.record(&mut message);
            let trace = ctx
                .event_scope(event)
                .and_then(ids_in_scope)
                .map(|ids| ids.trace_id);
            self.0.lock().unwrap().push((message.0, trace));
        }
    }

    /// The trace id recorded with `message`.
    fn trace_of(seen: &Seen, message: &str) -> Option<String> {
        seen.lock()
            .unwrap()
            .iter()
            .find(|(m, _)| m == message)
            .and_then(|(_, trace)| trace.clone())
    }

    /// A child spawn, blocking task, thread and join-set task log in the
    /// caller's trace; a detached task logs in none until it opens a root
    /// span, which starts a trace of its own.
    #[test]
    fn spawned_work_keeps_or_leaves_the_callers_trace() {
        let seen = Seen::default();
        let subscriber = tracing_subscriber::registry()
            .with(otel_layer())
            .with(trace_id_layer())
            .with(Capture(Arc::clone(&seen)));
        let _default = tracing::subscriber::set_default(subscriber);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(
            async {
                tracing::info!("caller");
                spawn(async { tracing::info!("child") }).await.unwrap();
                spawn_blocking(|| tracing::info!("blocking")).await.unwrap();
                spawn_thread(std::thread::Builder::new(), || tracing::info!("thread"))
                    .unwrap()
                    .join()
                    .unwrap();
                let mut set = JoinSet::new();
                set.spawn_traced(async { tracing::info!("set") });
                set.spawn_blocking_traced(|| tracing::info!("set blocking"));
                while set.join_next().await.is_some() {}
                spawn_detached(async {
                    tracing::info!("detached");
                    async { tracing::info!("unit") }
                        .instrument(crate::root_span!(target: "bookclerk::test", "unit"))
                        .await;
                })
                .await
                .unwrap();
            }
            .instrument(tracing::info_span!(target: "bookclerk::test", "request")),
        );
        let caller = trace_of(&seen, "caller").expect("the caller has a trace");
        for child in ["child", "blocking", "thread", "set", "set blocking"] {
            assert_eq!(trace_of(&seen, child).as_ref(), Some(&caller), "{child}");
        }
        assert_eq!(trace_of(&seen, "detached"), None);
        let unit = trace_of(&seen, "unit").expect("a root span has a trace");
        assert_ne!(unit, caller);
    }

    /// A task polled on another worker thread still logs to the caller's
    /// scoped subscriber, in the caller's trace.
    #[test]
    fn a_task_on_another_worker_logs_to_the_callers_subscriber() {
        let seen = Seen::default();
        let subscriber = tracing_subscriber::registry()
            .with(otel_layer())
            .with(trace_id_layer())
            .with(Capture(Arc::clone(&seen)));
        let _default = tracing::subscriber::set_default(subscriber);
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(
            async {
                tracing::info!("caller");
                spawn(async { tracing::info!("worker") }).await.unwrap();
                let mut set = JoinSet::new();
                set.spawn_traced(async { tracing::info!("set worker") });
                while set.join_next().await.is_some() {}
                spawn_service("test", async { tracing::info!("service") })
                    .await
                    .unwrap();
            }
            .instrument(tracing::info_span!(target: "bookclerk::test", "request")),
        );
        let caller = trace_of(&seen, "caller").expect("the caller has a trace");
        for child in ["worker", "set worker"] {
            assert_eq!(trace_of(&seen, child).as_ref(), Some(&caller), "{child}");
        }
        let service = trace_of(&seen, "service").expect("the service line is captured");
        assert_ne!(service, caller);
    }

    /// Records every `outcome` recorded on a span after it was created.
    struct Outcomes(Arc<Mutex<Vec<String>>>);

    impl<S: tracing::Subscriber> Layer<S> for Outcomes {
        fn on_record(
            &self,
            _span: &tracing::span::Id,
            values: &tracing::span::Record<'_>,
            _ctx: Context<'_, S>,
        ) {
            /// The `outcome` value, when the record has one.
            #[derive(Default)]
            struct Outcome(Option<String>);
            impl tracing::field::Visit for Outcome {
                fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
                    if field.name() == "outcome" {
                        self.0 = Some(value.to_owned());
                    }
                }
                fn record_debug(&mut self, _: &tracing::field::Field, _: &dyn std::fmt::Debug) {}
            }
            let mut outcome = Outcome::default();
            values.record(&mut outcome);
            self.0.lock().unwrap().extend(outcome.0);
        }
    }

    /// A failed pass records `exception` on its pass span; outside one
    /// nothing is recorded.
    #[test]
    fn a_failed_pass_records_an_exception() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let subscriber = tracing_subscriber::registry().with(Outcomes(Arc::clone(&seen)));
        let _default = tracing::subscriber::set_default(subscriber);
        fail_pass();
        pass_span("test").in_scope(fail_pass);
        assert_eq!(*seen.lock().unwrap(), ["exception"]);
    }
}
