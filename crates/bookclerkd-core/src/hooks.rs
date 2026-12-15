//! Behavior that lives above this crate, which code here and in the
//! feature crates reaches through the state ([`DaemonHooks`]).
//!
//! A lower daemon crate never names a higher one. Where it must start work
//! that a higher crate owns (the acquire runtime, the deployment
//! reconciler), the daemon registers that work on
//! [`crate::api::AppState::hooks`] when it builds the state, and the
//! functions here call it. A state without hooks (a test state built
//! without the daemon) answers as if the work could not run: nothing is
//! taken, reconciled or started, and the call says so.

use std::sync::Arc;

use futures::future::BoxFuture;

use crate::api::AppState;
use crate::jobs::{TakeFor, TakeRefused};

/// The daemon's behavior that feature crates start, registered on the
/// state by the daemon (`bookclerkd`).
pub trait DaemonHooks: Send + Sync {
    /// Starts, stops and re-admits plugin instances to match the stored
    /// deployments (the daemon's deployment reconciler).
    ///
    /// # Errors
    ///
    /// Returns the reconciler's error.
    fn reconcile_deployments<'a>(
        &'a self,
        state: &'a AppState,
    ) -> BoxFuture<'a, anyhow::Result<()>>;

    /// Takes a copy a branch offered into this node's destinations through
    /// the library's own acquire (see [`take_offered_copy`]).
    ///
    /// # Errors
    ///
    /// Returns why the copy was not taken.
    fn take_offered_copy<'a>(
        &'a self,
        offer: OfferedCopy<'a>,
    ) -> BoxFuture<'a, Result<bookclerk_acquire::AcquireResult, TakeRefused>>;

    /// Starts a run that copies stored editions to destinations that lack
    /// them (see [`spawn_stored_copies`]).
    fn spawn_stored_copies(&self, state: Arc<AppState>);
}

/// One branch offer to take, as [`take_offered_copy`] is called with it.
pub struct OfferedCopy<'a> {
    /// The daemon state.
    pub state: &'a AppState,
    /// The library store, read under an admission permit the caller holds
    /// through the commit.
    pub library: &'a bookclerk_library::LibraryStore,
    /// The upload session the copy arrived in.
    pub upload_id: &'a str,
    /// The holding whose title is taken.
    pub holding_id: &'a str,
    /// Whose offer it is.
    pub taking_for: TakeFor<'a>,
    /// The branch's files, as the acquire asks for them.
    pub copies: Arc<dyn bookclerk_acquire::LibraryCopies>,
    /// Whether the branch sent the companion PDF.
    pub offered_pdf: bool,
}

/// Reconciles plugin deployments now rather than at the next pass.
///
/// # Errors
///
/// Returns the reconciler's error, or an error when the state carries no
/// [`DaemonHooks`].
pub async fn reconcile_deployments(state: &AppState) -> anyhow::Result<()> {
    match state.hooks.get() {
        Some(hooks) => hooks.reconcile_deployments(state).await,
        None => anyhow::bail!("deployments cannot be reconciled: no daemon runtime is attached"),
    }
}

/// Takes the copy a branch offered of the title `holding_id` into this
/// node's destinations through the library's own acquire
/// (`docs/adr/copy-sources.md`). The daemon's acquire runtime runs it
/// under the node's work lock.
///
/// # Arguments
///
/// * `state` - The daemon state, carrying the hooks.
/// * `library` - The store, read under an admission permit held through the commit.
/// * `upload_id` - The upload session the copy arrived in.
/// * `holding_id` - The holding whose title is taken.
/// * `taking_for` - Whose offer it is.
/// * `copies` - The branch's files.
/// * `offered_pdf` - Whether the branch sent the companion PDF.
///
/// # Errors
///
/// Returns why the copy was not taken; [`TakeRefused::NotTaken`] when the
/// state carries no [`DaemonHooks`].
pub async fn take_offered_copy(
    state: &AppState,
    library: &bookclerk_library::LibraryStore,
    upload_id: &str,
    holding_id: &str,
    taking_for: TakeFor<'_>,
    copies: Arc<dyn bookclerk_acquire::LibraryCopies>,
    offered_pdf: bool,
) -> Result<bookclerk_acquire::AcquireResult, TakeRefused> {
    let Some(hooks) = state.hooks.get() else {
        tracing::warn!(
            holding_id,
            "no daemon runtime is attached; the offered copy was not taken"
        );
        return Err(TakeRefused::NotTaken);
    };
    hooks
        .take_offered_copy(OfferedCopy {
            state,
            library,
            upload_id,
            holding_id,
            taking_for,
            copies,
            offered_pdf,
        })
        .await
}

/// Starts a run that copies stored editions to the destinations deployed
/// here that lack them, as a local acquire would sync them (#689). Does
/// nothing, with a warning, when the state carries no [`DaemonHooks`].
///
/// # Arguments
///
/// * `state` - The daemon state, carrying the hooks.
pub fn spawn_stored_copies(state: Arc<AppState>) {
    match state.hooks.get() {
        Some(hooks) => hooks.spawn_stored_copies(Arc::clone(&state)),
        None => tracing::warn!("no daemon runtime is attached; stored copies not synced"),
    }
}
