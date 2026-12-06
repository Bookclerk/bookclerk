//! `bookclerkd` — long-running scan / acquire daemon with HTTP control plane.
//!
//! The host lives in the library half of this package; this binary parses
//! the command line and runs it behind the HTTP listeners.

use clap::Parser as _;

/// Stack reserved for the thread that drives the daemon's start-up and
/// listeners, in bytes (8 MiB, the Linux main-thread default).
///
/// Windows gives the process main thread 1 MiB. An unoptimized build's
/// start-up path (`start_host` through the first deployment reconcile and a
/// guest spawn) needs about 900 KiB of poll frames, so a debug daemon
/// overflowed there before it bound a listener.
const DAEMON_STACK_BYTES: usize = 8 * 1024 * 1024;

/// Runs the daemon on a thread with [`DAEMON_STACK_BYTES`] of stack.
///
/// # Errors
///
/// Returns an error when the OS refuses to start the daemon thread, and the
/// daemon's own error (see [`bookclerkd::run`]).
///
/// # Panics
///
/// Resumes a panic raised on the daemon thread.
fn main() -> anyhow::Result<()> {
    let args = bookclerkd::Args::parse();
    bookclerk_config::task::spawn_thread(
        std::thread::Builder::new()
            .name("bookclerkd".into())
            .stack_size(DAEMON_STACK_BYTES),
        move || daemon_main(args),
    )
    .map_err(|err| anyhow::anyhow!("could not start the daemon thread: {err}"))?
    .join()
    .unwrap_or_else(|payload| std::panic::resume_unwind(payload))
}

/// Builds the Tokio runtime and runs the daemon to completion on it.
///
/// # Arguments
///
/// * `args` - The parsed command line.
///
/// # Errors
///
/// Returns the daemon's own error (see [`bookclerkd::run`]).
#[tokio::main]
async fn daemon_main(args: bookclerkd::Args) -> anyhow::Result<()> {
    bookclerkd::run(args).await
}
