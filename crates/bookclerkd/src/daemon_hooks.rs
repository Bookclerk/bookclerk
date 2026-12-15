//! The daemon's [`DaemonHooks`]: the behavior of this crate that the
//! feature crates start through the state (the deployment reconciler and
//! the acquire runtime's branch takes).

use std::sync::Arc;

use bookclerkd_core::hooks::{DaemonHooks, OfferedCopy};
use futures::future::BoxFuture;

use crate::api::AppState;
use crate::jobs::TakeRefused;

/// The hooks this daemon registers on its state.
struct Hooks;

impl DaemonHooks for Hooks {
    fn reconcile_deployments<'a>(
        &'a self,
        state: &'a AppState,
    ) -> BoxFuture<'a, anyhow::Result<()>> {
        Box::pin(crate::config_authority::reconcile_deployments(state))
    }

    fn take_offered_copy<'a>(
        &'a self,
        offer: OfferedCopy<'a>,
    ) -> BoxFuture<'a, Result<bookclerk_acquire::AcquireResult, TakeRefused>> {
        Box::pin(crate::jobs::take_offered_copy(
            offer.state,
            offer.library,
            offer.upload_id,
            offer.holding_id,
            offer.taking_for,
            offer.copies,
            offer.offered_pdf,
        ))
    }

    fn spawn_stored_copies(&self, state: Arc<AppState>) {
        crate::jobs::spawn_stored_copies(state);
    }
}

/// Registers this daemon's hooks on `state`, once; a state that already
/// carries hooks keeps them.
///
/// # Arguments
///
/// * `state` - The state the daemon (or a test) just built.
pub(crate) fn install(state: &AppState) {
    let _ = state.hooks.set(Arc::new(Hooks));
}
