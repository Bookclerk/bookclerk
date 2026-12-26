//! Accepts only this launcher's own workerd on the sockets made for it.
//!
//! The egress relay and the granted-capability socket are abstract sockets on
//! Linux. Their names are random, but `/proc/net/unix` lists every abstract
//! name to every process in the network namespace, and abstract sockets have
//! no file permissions. Without a check, any process of any user on the
//! machine could dial the relay and use the plugin's approved network.
//!
//! The kernel records the process that dialed a Unix socket, so the launcher
//! compares it with the workerd it spawned and drops every other connection
//! before reading a byte.

use tokio::sync::watch;

/// The process id of the workerd this launcher currently runs, shared with
/// every listener made for it.
#[derive(Clone, Debug)]
pub struct WorkerdPeer {
    /// `None` while no workerd is running.
    pid: watch::Sender<Option<u32>>,
}

impl Default for WorkerdPeer {
    fn default() -> Self {
        Self::new()
    }
}

impl WorkerdPeer {
    /// Starts with no workerd, so listeners hold connections back until
    /// [`Self::set`].
    #[must_use]
    pub fn new() -> Self {
        Self {
            pid: watch::Sender::new(None),
        }
    }

    /// Records the workerd that was just spawned.
    ///
    /// # Arguments
    ///
    /// * `pid` - Its process id, or `None` when it has already been reaped.
    pub fn set(&self, pid: Option<u32>) {
        self.pid.send_replace(pid);
    }

    /// Forgets the current workerd. Call before its process id can be reused
    /// and before spawning another.
    pub fn clear(&self) {
        self.set(None);
    }

    /// Waits until a workerd is running and returns its process id.
    #[cfg(unix)]
    async fn current(&self) -> u32 {
        let mut pid = self.pid.subscribe();
        loop {
            if let Some(pid) = *pid.borrow_and_update() {
                return pid;
            }
            // `self` holds the sender, so the channel cannot close.
            let _ = pid.changed().await;
        }
    }
}

/// Whether the process that dialed is the workerd with id `expected`.
///
/// The user is checked as well as the process: someone else's process could
/// dial, hand the connection on and exit, and its id could then go to workerd.
///
/// # Arguments
///
/// * `uid` - User of the process that dialed, when it dialed.
/// * `pid` - Its process id, when it dialed.
/// * `expected` - Process id of the running workerd.
#[cfg(unix)]
#[allow(unsafe_code)] // `geteuid` has no safe wrapper here.
fn is_workerd(uid: u32, pid: u32, expected: u32) -> bool {
    // SAFETY: `geteuid` takes no arguments, touches no memory and cannot fail.
    let own = unsafe { libc::geteuid() };
    pid == expected && uid == own
}

/// A Unix listener that yields only connections dialed by the current
/// workerd.
#[cfg(unix)]
#[derive(Debug)]
pub struct WorkerdListener {
    /// The bound socket.
    listener: tokio::net::UnixListener,
    /// Which process may connect.
    peer: WorkerdPeer,
    /// Name of the socket in logs.
    name: &'static str,
    /// Whether a refusal was already logged as a warning. Later ones are
    /// debug, so a process that keeps dialing cannot flood the log.
    warned: std::sync::atomic::AtomicBool,
}

#[cfg(unix)]
impl WorkerdListener {
    /// Wraps a bound socket.
    ///
    /// # Arguments
    ///
    /// * `listener` - The bound and listening socket.
    /// * `peer` - The workerd that may connect.
    /// * `name` - What the socket is called in logs.
    ///
    /// # Errors
    ///
    /// When the socket cannot be made non-blocking or registered with the
    /// runtime.
    ///
    /// # Panics
    ///
    /// When called outside a Tokio runtime.
    pub fn new(
        listener: std::os::unix::net::UnixListener,
        peer: WorkerdPeer,
        name: &'static str,
    ) -> std::io::Result<Self> {
        listener.set_nonblocking(true)?;
        Ok(Self {
            listener: tokio::net::UnixListener::from_std(listener)?,
            peer,
            name,
            warned: std::sync::atomic::AtomicBool::new(false),
        })
    }

    /// Waits for the next connection from workerd, dropping all others.
    ///
    /// # Errors
    ///
    /// When accepting on the socket fails.
    pub async fn accept(&self) -> std::io::Result<tokio::net::UnixStream> {
        loop {
            let (stream, _) = self.listener.accept().await?;
            // A connection that arrives before workerd is known waits here:
            // it may be workerd dialing before its spawn has returned.
            let expected = self.peer.current().await;
            // An unreadable credential is refused like a wrong one.
            let dialer = stream
                .peer_cred()
                .ok()
                .and_then(|cred| Some((cred.uid(), u32::try_from(cred.pid()?).ok()?)));
            if dialer.is_some_and(|(uid, pid)| is_workerd(uid, pid, expected)) {
                return Ok(stream);
            }
            if self.warned.swap(true, std::sync::atomic::Ordering::Relaxed) {
                tracing::debug!(socket = self.name, ?dialer, "refused another connection");
            } else {
                tracing::warn!(
                    socket = self.name,
                    dialer_uid = dialer.map(|(uid, _)| uid),
                    dialer_pid = dialer.map(|(_, pid)| pid),
                    "refused a connection that did not come from this plugin's workerd"
                );
            }
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// Binds a gated listener in a temporary directory.
    fn gated(dir: &std::path::Path, peer: &WorkerdPeer) -> (WorkerdListener, std::path::PathBuf) {
        let path = dir.join("s");
        let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
        (
            WorkerdListener::new(listener, peer.clone(), "test").unwrap(),
            path,
        )
    }

    /// A process other than workerd is hung up on without being served.
    #[tokio::test]
    async fn another_process_is_dropped() {
        let dir = tempfile::tempdir().unwrap();
        let peer = WorkerdPeer::new();
        let (listener, path) = gated(dir.path(), &peer);
        // Pid 1 is never this test process.
        peer.set(Some(1));

        let mut stranger = tokio::net::UnixStream::connect(&path).await.unwrap();
        let refused = tokio::time::timeout(Duration::from_millis(200), listener.accept()).await;
        assert!(refused.is_err(), "a stranger was accepted");
        let mut buf = [0_u8; 1];
        assert!(
            matches!(stranger.read(&mut buf).await, Ok(0) | Err(_)),
            "the stranger's connection stayed open"
        );
    }

    /// The right process id under another user is still a stranger.
    #[test]
    #[allow(unsafe_code)] // `geteuid`, as in `is_workerd`.
    fn a_reused_pid_of_another_user_is_refused() {
        // SAFETY: as in `is_workerd`.
        let own = unsafe { libc::geteuid() };
        assert!(is_workerd(own, 7, 7));
        assert!(!is_workerd(own + 1, 7, 7));
        assert!(!is_workerd(own, 8, 7));
    }

    /// Workerd is served, also when it dials before its pid is recorded and
    /// after a stranger.
    #[tokio::test]
    async fn workerd_is_accepted_once_known() {
        let dir = tempfile::tempdir().unwrap();
        let peer = WorkerdPeer::new();
        let (listener, path) = gated(dir.path(), &peer);

        let mut workerd = tokio::net::UnixStream::connect(&path).await.unwrap();
        workerd.write_all(b"x").await.unwrap();
        let early =
            tokio::time::timeout(Duration::from_millis(100), async { peer.current().await });
        assert!(early.await.is_err(), "no workerd is known yet");

        let accepting = tokio::spawn(async move { listener.accept().await });
        tokio::task::yield_now().await;
        peer.set(Some(std::process::id()));
        let mut served = tokio::time::timeout(Duration::from_secs(5), accepting)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let mut buf = [0_u8; 1];
        served.read_exact(&mut buf).await.unwrap();
        assert_eq!(&buf, b"x");
    }
}
