//! What the desktop window's in-process host marks on the requests it
//! routes ([`WindowRequest`], [`as_window`]); the host itself lives in the
//! daemon's `embedded` module.

use std::future::Future;

/// Marks a request the window handed to the router. The window refuses
/// pages from other origins itself, before routing, so the cookie CSRF
/// check (`csrf::require_csrf_for_cookie_api`), which compares `Origin` with
/// `integrations.public_origin`, does not apply. Starting to impersonate
/// leaves the patron's own session alone, because the window keeps it
/// sealed for its next launch. Only the embedded host can set the mark: it
/// is a request extension, not a header.
#[derive(Debug, Clone, Copy)]
pub struct WindowRequest;

tokio::task_local! {
    /// Set while the router answers a request the window handed it.
    static WINDOW_REQUEST: ();
}

/// Runs `answer` (the router answering one request) as a request of the
/// desktop window's, so [`in_window`] is true inside it.
///
/// The window's process may serve browsers over its own listeners at the
/// same time, so this belongs to the request, not to the process. Like
/// [`WindowRequest`], nothing a client sends can set it.
///
/// # Arguments
///
/// * `answer` - The router's future for the request.
///
/// # Returns
///
/// What `answer` returned.
pub async fn as_window<F: Future>(answer: F) -> F::Output {
    WINDOW_REQUEST.scope((), answer).await
}

/// Whether the request being answered came from the desktop window (see
/// [`as_window`]). False in a task the handler spawned.
#[must_use]
pub fn in_window() -> bool {
    WINDOW_REQUEST.try_with(|()| ()).is_ok()
}

#[cfg(test)]
mod tests {
    use super::{as_window, in_window};

    #[tokio::test]
    async fn only_the_window_s_own_request_is_in_the_window() {
        assert!(!in_window());
        let (window, browser) = tokio::join!(
            as_window(async {
                tokio::task::yield_now().await;
                in_window()
            }),
            async {
                tokio::task::yield_now().await;
                in_window()
            }
        );
        assert!(window);
        assert!(!browser, "a browser's request beside it is not");
        assert!(!in_window());
    }
}
