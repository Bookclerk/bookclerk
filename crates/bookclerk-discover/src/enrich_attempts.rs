//! Which editions the metadata providers were asked about without filling
//! or matching them, so they are left alone until a retry is due
//! (`edition_enrich_attempts`).

use std::collections::HashSet;
use std::time::Duration;

use bookclerk_enrich::MetadataProviders;
use bookclerk_library::{EnrichAttemptOutcome, LibraryStore};
use chrono::{DateTime, Utc};

use crate::error::Result;

/// The attempts of one kind of ask.
///
/// The deployed providers are part of the name attempts are recorded under,
/// so deploying another one asks again about every edition the earlier ones
/// did not know, rather than waiting for the retry.
pub(crate) struct EnrichAttempts {
    /// The name of asks every provider answered.
    settled: String,
    /// The name of asks some provider failed: it might have known more.
    unsettled: String,
    /// How long an edition waits after a settled ask.
    retry_after: Duration,
    /// How long it waits after an unsettled one.
    unsettled_retry_after: Duration,
}

impl EnrichAttempts {
    /// The attempts of `enricher` while `providers` are deployed.
    pub(crate) fn new(
        enricher: &str,
        providers: &dyn MetadataProviders,
        retry_after: Duration,
        unsettled_retry_after: Duration,
    ) -> Self {
        let mut keys = providers.provider_keys();
        keys.sort();
        keys.dedup();
        let keys = keys.join(",");
        Self {
            settled: format!("{enricher}:{keys}"),
            unsettled: format!("{enricher}.unsettled:{keys}"),
            retry_after,
            // An unsettled ask never waits longer than a settled one.
            unsettled_retry_after: unsettled_retry_after.min(retry_after),
        }
    }

    /// The editions among `edition_ids` whose retry is not due yet.
    ///
    /// # Errors
    ///
    /// Returns an error when the library cannot be read.
    pub(crate) async fn waiting(
        &self,
        library: &LibraryStore,
        edition_ids: &[String],
    ) -> Result<HashSet<String>> {
        let mut waiting = library
            .enrich_attempted_since(&self.settled, edition_ids, counts_from(self.retry_after))
            .await?;
        waiting.extend(
            library
                .enrich_attempted_since(
                    &self.unsettled,
                    edition_ids,
                    counts_from(self.unsettled_retry_after),
                )
                .await?,
        );
        Ok(waiting)
    }

    /// Records that asking about `edition_id` ended in `outcome`. `settled`
    /// says whether every provider answered.
    ///
    /// # Errors
    ///
    /// Returns an error when the library cannot be written.
    pub(crate) async fn record(
        &self,
        library: &LibraryStore,
        edition_id: &str,
        settled: bool,
        outcome: EnrichAttemptOutcome,
    ) -> Result<()> {
        let name = if settled {
            &self.settled
        } else {
            &self.unsettled
        };
        library
            .record_enrich_attempt(edition_id, name, outcome)
            .await?;
        Ok(())
    }
}

/// The time from which an attempt still counts, when an edition is asked
/// about again after `retry_after`.
fn counts_from(retry_after: Duration) -> DateTime<Utc> {
    let retry_after = chrono::Duration::from_std(retry_after).unwrap_or(chrono::Duration::MAX);
    Utc::now()
        .checked_sub_signed(retry_after)
        .unwrap_or(DateTime::<Utc>::MIN_UTC)
}
