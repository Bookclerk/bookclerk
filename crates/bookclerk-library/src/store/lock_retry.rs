//! Repeat a library read while a peer writer holds the SQLite file, and a
//! consume-once op whose reply was lost.

use std::future::Future;
use std::time::Duration;

use crate::error::{LibraryError, Result};

/// Rereads while another connection holds the database file.
const READ_LOCK_ATTEMPTS: u32 = 8;

/// True when `err` is SQLite file-lock contention from an overlapping writer.
///
/// Matches the search rebuild helper: only `SQLITE_BUSY` and `SQLITE_LOCKED`.
/// A guest `maxResultBytes` failure is [`LibraryError::Unavailable`] on some
/// paths and must not be slept on as a lock.
pub(crate) fn is_lock_contention(err: &LibraryError) -> bool {
    let upper = err.to_string().to_ascii_uppercase();
    upper.contains("SQLITE_BUSY") || upper.contains("SQLITE_LOCKED")
}

/// Runs `op` until it succeeds or the lock-contention budget is spent.
///
/// The first wait is 20 ms and doubles, capped at 250 ms. `op` is started
/// again after each wait. A failure that is not file-lock contention returns
/// immediately.
pub(crate) async fn retry_read_lock<T, F, Fut>(mut op: F) -> Result<T>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<T>>,
{
    let mut pause = Duration::from_millis(20);
    let mut attempt = 0u32;
    loop {
        match op().await {
            Ok(value) => return Ok(value),
            Err(err) if is_lock_contention(&err) && attempt + 1 < READ_LOCK_ATTEMPTS => {
                attempt += 1;
                tokio::time::sleep(pause).await;
                pause = (pause * 2).min(Duration::from_millis(250));
            }
            Err(err) => return Err(err),
        }
    }
}

/// Attempts of a consume-once op whose reply may have been lost.
const LOST_CONSUME_ATTEMPTS: u32 = 3;

/// Runs a consume-once op again while it fails with
/// [`LibraryError::Unavailable`] (a lost or ambiguous reply), up to
/// [`LOST_CONSUME_ATTEMPTS`] in all.
///
/// `op` must reuse the request's [`crate::ConsumeCallId`], so an attempt
/// that committed before its reply was lost replays its receipt instead of
/// reporting the row as already consumed. Any other failure returns at once.
pub(crate) async fn retry_lost_consume<T, F, Fut>(mut op: F) -> Result<T>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<T>>,
{
    let mut attempt = 1u32;
    loop {
        match op().await {
            Err(LibraryError::Unavailable(_)) if attempt < LOST_CONSUME_ATTEMPTS => {
                attempt += 1;
            }
            other => return other,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{is_lock_contention, retry_lost_consume};
    use crate::error::LibraryError;

    #[test]
    fn result_cap_is_not_a_database_lock() {
        let size = LibraryError::Unavailable(
            "query result is 300000 bytes; maxResultBytes is 262144".into(),
        );
        assert!(
            !is_lock_contention(&size),
            "a result-byte cap must not be retried as SQLITE_BUSY"
        );
        let busy = LibraryError::Unavailable("SQLITE_BUSY (5): database is locked".into());
        assert!(is_lock_contention(&busy));
        let locked = LibraryError::Other(anyhow::anyhow!("SQLITE_LOCKED"));
        assert!(is_lock_contention(&locked));
    }

    #[tokio::test]
    async fn a_lost_consume_is_retried_and_other_failures_are_not() {
        let mut calls = 0u32;
        let out: crate::error::Result<u32> = retry_lost_consume(|| {
            calls += 1;
            let n = calls;
            async move {
                if n < 2 {
                    Err(LibraryError::Unavailable("reply lost".into()))
                } else {
                    Ok(n)
                }
            }
        })
        .await;
        assert_eq!(out.unwrap(), 2);

        let mut calls = 0u32;
        let out: crate::error::Result<()> = retry_lost_consume(|| {
            calls += 1;
            async { Err(LibraryError::Unavailable("still lost".into())) }
        })
        .await;
        assert!(matches!(out, Err(LibraryError::Unavailable(_))));
        assert_eq!(calls, 3, "three attempts in all");

        let mut calls = 0u32;
        let out: crate::error::Result<()> = retry_lost_consume(|| {
            calls += 1;
            async { Err(LibraryError::Other(anyhow::anyhow!("bad"))) }
        })
        .await;
        assert!(matches!(out, Err(LibraryError::Other(_))));
        assert_eq!(calls, 1);
    }
}
