//! Opening the app again shows the one already running, on Linux.
//!
//! The running app owns a name on the session bus ([`NAME`]). A second
//! start finds the name taken, asks its owner to show the window and ends.
//! That request carries nothing, so there is nothing in it to check; any
//! program of the person's session can send it, and all it does is bring the
//! window to the front.
//!
//! Windows and macOS use `tauri-plugin-single-instance`, whose Linux half
//! would bring a second D-Bus stack.

use std::time::Duration;

use anyhow::Context as _;
use zbus::connection::Builder;
use zbus::fdo::{self, RequestNameFlags};

/// The bus name the running app owns.
const NAME: &str = "app.bookclerk.desktop.Instance";
/// Where the running app serves [`Window`].
const PATH: &str = "/app/bookclerk/desktop/Instance";
/// How long a second start waits for the running app to answer.
const ANSWER_WITHIN: Duration = Duration::from_secs(10);

/// What the running app serves to later starts.
struct Window<F> {
    /// Brings the window to the front.
    show: F,
}

#[zbus::interface(name = "app.bookclerk.desktop.Instance")]
impl<F: Fn() + Send + Sync + 'static> Window<F> {
    /// Brings the window to the front.
    fn show(&self) {
        (self.show)();
    }
}

/// The running app, as a later start sees it.
#[zbus::proxy(
    interface = "app.bookclerk.desktop.Instance",
    default_service = "app.bookclerk.desktop.Instance",
    default_path = "/app/bookclerk/desktop/Instance"
)]
trait Window {
    /// Brings the window to the front.
    fn show(&self) -> zbus::Result<()>;
}

/// This process is the running app for as long as it keeps this.
pub struct Instance {
    /// The connection that owns [`NAME`]; the name goes with it.
    conn: zbus::Connection,
}

impl Instance {
    /// Gives the name up, so that the next start becomes the running app
    /// while this one still ends.
    pub async fn release(&self) {
        if let Err(err) = self.conn.release_name(NAME).await {
            tracing::warn!(error = %err, "the next start may take this one for the running app");
        }
    }
}

/// What this start is.
pub enum Start {
    /// The only one: go on. It holds nothing when there is no session bus,
    /// or none that gives out the name, to tell a later start.
    First(Option<Instance>),
    /// Another one runs already, and has been told: end.
    Again,
}

/// Finds out whether the app is running already, and shows its window if
/// so.
///
/// # Arguments
///
/// * `in_background` - Whether this start asks for no window, and then
///   leaves the running app's alone.
/// * `show` - Brings this app's window to the front, for later starts.
///
/// # Errors
///
/// When the app is running but does not answer.
pub async fn claim(
    in_background: bool,
    show: impl Fn() + Send + Sync + 'static,
) -> anyhow::Result<Start> {
    claim_on(Builder::session(), in_background, show).await
}

/// [`claim`] on the bus that `builder` connects to.
///
/// # Errors
///
/// As [`claim`].
async fn claim_on(
    builder: Builder<'_>,
    in_background: bool,
    show: impl Fn() + Send + Sync + 'static,
) -> anyhow::Result<Start> {
    let conn = builder
        .method_timeout(ANSWER_WITHIN)
        .serve_at(PATH, Window { show })
        .build()
        .await;
    let conn = match conn {
        Ok(conn) => conn,
        Err(err) => {
            tracing::warn!(error = %err, "no session bus; opening the app again starts another");
            return Ok(Start::First(None));
        }
    };
    loop {
        // Never queue for the name, nor let a later start take it over.
        match conn
            .request_name_with_flags(NAME, RequestNameFlags::DO_NOT_QUEUE)
            .await
        {
            Ok(_) => return Ok(Start::First(Some(Instance { conn }))),
            Err(zbus::Error::NameTaken) if in_background => return Ok(Start::Again),
            Err(zbus::Error::NameTaken) => {}
            Err(err) => {
                tracing::warn!(error = %err, "the session bus gave no name; opening the app again starts another");
                return Ok(Start::First(None));
            }
        }
        match WindowProxy::new(&conn).await?.show().await {
            Ok(()) => return Ok(Start::Again),
            // It ended in between, so the name is free again.
            Err(zbus::Error::FDO(err)) if has_ended(&err) => {}
            Err(err) => {
                return Err(err).context("Bookclerk is already running but does not answer");
            }
        }
    }
}

/// Whether the bus says that nothing has the name any more.
fn has_ended(err: &fdo::Error) -> bool {
    matches!(
        err,
        fdo::Error::ServiceUnknown(_) | fdo::Error::NameHasNoOwner(_) | fdo::Error::NoReply(_)
    )
}

#[cfg(test)]
mod tests {
    use std::os::unix::net::UnixStream;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    use super::*;

    /// The bus's answer that the name is the caller's.
    const PRIMARY_OWNER: u32 = 1;
    /// The bus's answer that another connection has the name.
    const EXISTS: u32 = 3;

    /// A stand-in for the bus.
    struct FakeBus {
        /// The answers to the next requests for a name, last first.
        answers: Mutex<Vec<u32>>,
        /// The flags of the requests so far.
        flags: Arc<Mutex<Vec<u32>>>,
    }

    #[zbus::interface(name = "org.freedesktop.DBus")]
    impl FakeBus {
        /// Greets a new connection.
        fn hello(&self) -> &'static str {
            ":1.7"
        }

        /// Takes any subscription.
        fn add_match(&self, _rule: &str) {}

        /// Ends any subscription.
        fn remove_match(&self, _rule: &str) {}

        /// Gives the next prepared answer.
        fn request_name(&self, name: &str, flags: u32) -> u32 {
            assert_eq!(name, NAME);
            self.flags.lock().unwrap().push(flags);
            self.answers.lock().unwrap().pop().unwrap()
        }
    }

    /// The running app at the other end of the bus.
    struct Running {
        /// How often it was asked for its window.
        shown: Arc<AtomicUsize>,
        /// Whether it ends before the first request reaches it.
        ends: bool,
    }

    #[zbus::interface(name = "app.bookclerk.desktop.Instance")]
    impl Running {
        /// Counts the request.
        ///
        /// # Errors
        ///
        /// What the bus answers for a program that has ended.
        fn show(&self) -> fdo::Result<()> {
            self.shown.fetch_add(1, Ordering::SeqCst);
            if self.ends {
                return Err(fdo::Error::ServiceUnknown("gone".into()));
            }
            Ok(())
        }
    }

    /// Starts the app against a bus that gives `answers`.
    ///
    /// # Returns
    ///
    /// What the start is, and how often the running app was asked for its
    /// window.
    async fn start(in_background: bool, answers: &[u32], ends: bool) -> (Start, usize) {
        let (ours, theirs) = UnixStream::pair().unwrap();
        let shown = Arc::new(AtomicUsize::new(0));
        let flags = Arc::new(Mutex::new(Vec::new()));
        let bus = Builder::unix_stream(theirs)
            .server(zbus::Guid::generate())
            .p2p()
            .serve_at(
                "/org/freedesktop/DBus",
                FakeBus {
                    answers: Mutex::new(answers.iter().rev().copied().collect()),
                    flags: Arc::clone(&flags),
                },
            )
            .serve_at(
                PATH,
                Running {
                    shown: Arc::clone(&shown),
                    ends,
                },
            )
            .build();
        let claimed = claim_on(Builder::unix_stream(ours), in_background, || {});
        let (bus, start) = tokio::join!(bus, claimed);
        let _bus = bus.unwrap();
        // Neither replacing an owner nor letting anyone replace this one.
        let asked = flags.lock().unwrap().clone();
        assert_eq!(
            asked,
            vec![RequestNameFlags::DO_NOT_QUEUE.bits(); answers.len()]
        );
        (start.unwrap(), shown.load(Ordering::SeqCst))
    }

    #[tokio::test]
    async fn the_first_start_goes_on() {
        let (start, shown) = start(false, &[PRIMARY_OWNER], false).await;
        assert!(matches!(start, Start::First(Some(_))));
        assert_eq!(shown, 0);
    }

    #[tokio::test]
    async fn a_second_start_shows_the_running_window_and_ends() {
        let (start, shown) = start(false, &[EXISTS], false).await;
        assert!(matches!(start, Start::Again));
        assert_eq!(shown, 1);
    }

    #[tokio::test]
    async fn a_second_start_in_the_background_just_ends() {
        let (start, shown) = start(true, &[EXISTS], false).await;
        assert!(matches!(start, Start::Again));
        assert_eq!(shown, 0);
    }

    #[tokio::test]
    async fn a_start_as_the_running_app_ends_takes_its_place() {
        let (start, shown) = start(false, &[EXISTS, PRIMARY_OWNER], true).await;
        assert!(matches!(start, Start::First(Some(_))));
        assert_eq!(shown, 1);
    }

    #[tokio::test]
    async fn without_a_session_bus_the_app_starts() {
        let (ours, theirs) = UnixStream::pair().unwrap();
        drop(theirs);
        let start = claim_on(Builder::unix_stream(ours), false, || {})
            .await
            .unwrap();
        assert!(matches!(start, Start::First(None)));
    }

    #[tokio::test]
    async fn a_later_start_reaches_the_window() {
        let (ours, theirs) = UnixStream::pair().unwrap();
        let shown = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&shown);
        let show = move || {
            count.fetch_add(1, Ordering::SeqCst);
        };
        let running = Builder::unix_stream(ours)
            .p2p()
            .serve_at(PATH, Window { show })
            .build();
        let later = Builder::unix_stream(theirs)
            .server(zbus::Guid::generate())
            .p2p()
            .build();
        let (_running, later) = tokio::try_join!(running, later).unwrap();
        WindowProxy::new(&later)
            .await
            .unwrap()
            .show()
            .await
            .unwrap();
        assert_eq!(shown.load(Ordering::SeqCst), 1);
    }
}
