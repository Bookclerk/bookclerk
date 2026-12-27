//! `bookclerkd` — long-running scan / acquire daemon with HTTP control plane.
//!
//! The host lives in the library half of this package; this binary parses
//! the command line and runs it behind the HTTP listeners, on a thread whose
//! stack does not depend on the OS (see [`bookclerkd::DAEMON_STACK_BYTES`]).

use clap::Parser as _;

fn main() -> anyhow::Result<()> {
    bookclerk_config::take_environment_secrets();
    bookclerkd::run_on_daemon_thread(bookclerkd::Args::parse())
}
