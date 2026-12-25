//! Argon2id work for request handlers.
//!
//! One hash takes tens of milliseconds and 19 MiB on purpose. Run inside a
//! handler it would hold up a runtime worker, and a burst of sign-ins would
//! hold many at once, so the work runs on blocking threads, a few hashes at a
//! time; the rest wait their turn.

use std::sync::{Arc, LazyLock};

use anyhow::Context as _;
use tokio::sync::Semaphore;
use zeroize::Zeroizing;

use crate::recovery_code::RecoveryCode;
use crate::{hash_password, verify_password, LibraryError, Result};

/// Most hashes computed at once, on hosts with that many cores.
const MAX_AT_ONCE: usize = 4;

/// Turns for hash work: one for each core, up to [`MAX_AT_ONCE`].
static TURNS: LazyLock<Arc<Semaphore>> = LazyLock::new(|| {
    let cores = std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get);
    Arc::new(Semaphore::new(cores.min(MAX_AT_ONCE)))
});

/// Runs `work` on a blocking thread once it has a turn.
///
/// The turn is held until the work ends, also when the caller gives up
/// waiting, so abandoned requests cannot pile hashes up.
///
/// # Errors
///
/// Returns what `work` returns, or [`LibraryError::Other`] when it panics.
async fn in_turn<R: Send + 'static>(
    work: impl FnOnce() -> Result<R> + Send + 'static,
) -> Result<R> {
    let turn = Arc::clone(&TURNS)
        .acquire_owned()
        .await
        .context("password hashing has stopped")
        .map_err(LibraryError::Other)?;
    bookclerk_config::task::spawn_blocking(move || {
        let _turn = turn;
        work()
    })
    .await
    .context("password hashing failed")
    .map_err(LibraryError::Other)?
}

/// Hashes a new password as [`hash_password`] does, off the async workers.
///
/// # Arguments
///
/// * `password` - Plaintext password; never logged or stored.
///
/// # Returns
///
/// The PHC-formatted Argon2id hash to store.
///
/// # Errors
///
/// Returns [`LibraryError::Other`] when hashing fails.
pub async fn hash_new_password(password: &str) -> Result<String> {
    let password = Zeroizing::new(password.to_string());
    in_turn(move || Ok(hash_password(&password)?)).await
}

/// Checks a password as [`verify_password`] does, off the async workers.
///
/// Without a stored hash (no such account, or one without a password) the
/// answer is always no, after the same amount of work, so how long a refusal
/// takes does not tell the cases apart.
///
/// # Arguments
///
/// * `password` - Candidate plaintext password.
/// * `stored` - The account's PHC hash, when it has one.
///
/// # Returns
///
/// `true` only when `stored` is a hash of `password`.
///
/// # Errors
///
/// Returns [`LibraryError::Other`] when the stored hash cannot be read.
pub async fn check_password(password: &str, stored: Option<&str>) -> Result<bool> {
    /// A hash of a password nobody knows, made once.
    static DECOY: LazyLock<Option<String>> =
        LazyLock::new(|| hash_password(&uuid::Uuid::new_v4().to_string()).ok());

    let password = Zeroizing::new(password.to_string());
    let stored = stored.map(str::to_owned);
    in_turn(move || match (stored, DECOY.as_deref()) {
        (Some(stored), _) => Ok(verify_password(&password, &stored)?),
        (None, Some(decoy)) => {
            verify_password(&password, decoy)?;
            Ok(false)
        }
        (None, None) => Ok(false),
    })
    .await
}

/// Checks a recovery code as [`RecoveryCode::verify`] does, off the async
/// workers.
///
/// # Arguments
///
/// * `code` - The code as typed.
/// * `stored` - The hash stored for the code's selector.
///
/// # Errors
///
/// Returns [`LibraryError::Other`] when the stored hash cannot be read.
pub async fn check_recovery_code(code: &RecoveryCode, stored: String) -> Result<bool> {
    let code = code.clone();
    in_turn(move || Ok(code.verify(&stored)?)).await
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::sync::atomic::{AtomicUsize, Ordering};

    /// Test-only password (assembled at runtime so scanners do not take a
    /// literal for a shipped secret).
    fn sample() -> String {
        ["correct", " ", "horse"].concat()
    }

    #[tokio::test]
    async fn checks_match_only_the_stored_password() {
        let hash = hash_new_password(&sample()).await.unwrap();
        assert!(check_password(&sample(), Some(&hash)).await.unwrap());
        assert!(!check_password("other", Some(&hash)).await.unwrap());
        assert!(!check_password(&sample(), None).await.unwrap());
        assert!(check_password(&sample(), Some("not a hash")).await.is_err());
    }

    /// However many callers ask, only so many run, and giving up does not
    /// free a turn early.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn only_a_few_run_at_once() {
        static RUNNING: AtomicUsize = AtomicUsize::new(0);
        static MOST: AtomicUsize = AtomicUsize::new(0);
        let work = || {
            let now = RUNNING.fetch_add(1, Ordering::SeqCst) + 1;
            MOST.fetch_max(now, Ordering::SeqCst);
            std::thread::sleep(std::time::Duration::from_millis(20));
            RUNNING.fetch_sub(1, Ordering::SeqCst);
            Ok(())
        };
        let abandoned = (0..20).map(|_| in_turn(work));
        let _ = tokio::time::timeout(
            std::time::Duration::from_millis(5),
            futures::future::join_all(abandoned),
        )
        .await;
        for result in futures::future::join_all((0..20).map(|_| in_turn(work))).await {
            result.unwrap();
        }
        let most = MOST.load(Ordering::SeqCst);
        assert!((1..=MAX_AT_ONCE).contains(&most), "{most} ran at once");
    }
}
