//! Alerts for the people who run the library about jobs that failed for
//! good: the host's `job_failed` and `store_sign_in_expired` notifications
//! (`docs/server/notifications.md`).
//!
//! An alert goes wherever an administrator routes its type, which may be a
//! chat channel many people read. So it names the kind of work and the
//! plugin, and leaves the rest to the page it links to: no account, no
//! title and no error text, which may quote either.

use bookclerk_library::notifications::{
    host_notification_type, NewNotification, JOB_FAILED_NOTIFICATION_TYPE,
    STAFF_ALERTS_NOTIFICATION_TYPE, STORE_SIGN_IN_EXPIRED_NOTIFICATION_TYPE,
};
use bookclerk_library::{JobKind, JobRecord, JobState, LibraryStore};
use bookclerk_plugin_abi::{NotificationAlertAction, NotificationAudience, NotificationField};
use bookclerk_source::SourceError;
use tracing::warn;

use crate::api::AppState;
use crate::plugin_names::PluginNames;

/// How long one alert keeps later ones about the same kind of work and
/// plugin quiet: a store that is down fails every scan until it is back.
const QUIET: chrono::Duration = chrono::Duration::hours(24);

/// Why a job failed, as far as its alert tells failures apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobFailure {
    /// The store turned down the account's saved sign-in, so trying again
    /// does not help until someone signs in.
    SignInRefused,
    /// Anything else, or a cause nobody reported.
    Other,
}

impl JobFailure {
    /// Reads the cause from what the job's handler returned.
    #[must_use]
    pub fn of(err: &anyhow::Error) -> Self {
        let refused = err
            .chain()
            .any(|cause| matches!(cause.downcast_ref(), Some(SourceError::Auth(_))));
        if refused {
            Self::SignInRefused
        } else {
            Self::Other
        }
    }
}

/// Raises the alert for a job whose last try just ended, if it failed: to the
/// channels its type is routed to, and to each Administrator and Owner who
/// gets `staff_alerts` at an address of their own. A failure to raise it is logged:
/// the job's own outcome is already stored.
///
/// # Arguments
///
/// * `state` - The daemon.
/// * `library` - The library the job is in.
/// * `job_id` - The job. One that waits for another try raises nothing.
/// * `failure` - Why it failed.
pub async fn alert_failed_job(
    state: &AppState,
    library: &LibraryStore,
    job_id: &str,
    failure: JobFailure,
) {
    let job = match library.get_job(job_id).await {
        Ok(Some(job)) if job.state == JobState::Failed => job,
        Ok(_) => return,
        Err(err) => {
            warn!(%job_id, error = %err, "could not read a failed job to alert about it");
            return;
        }
    };
    let plugin = match plugin_reference(&job) {
        Some(reference) => Some(PluginNames::load(state, library).await.name_of(reference)),
        None => None,
    };
    let Some(alert) = alert_for(&job, plugin.as_deref(), failure) else {
        return;
    };
    let limits = crate::jobs::notify_queue_limits(state).await;
    if let Err(err) = library.route_alert(&alert, QUIET, limits).await {
        warn!(%job_id, error = %err, "could not raise the alert for a failed job");
    }
    let staff = match library
        .patrons_reached_by(STAFF_ALERTS_NOTIFICATION_TYPE)
        .await
    {
        Ok(staff) => staff,
        Err(err) => {
            warn!(%job_id, error = %err, "could not read who wants alerts at their own address");
            return;
        }
    };
    for patron in staff {
        let own = NewNotification {
            notification_type: STAFF_ALERTS_NOTIFICATION_TYPE.into(),
            audience: NotificationAudience::Patron,
            patron: Some(patron),
            ..alert.clone()
        };
        if let Err(err) = library.route_alert(&own, QUIET, limits).await {
            warn!(%job_id, patron, error = %err, "could not raise a staff alert");
        }
    }
}

/// [`alert_failed_job`] for each job the library itself ended: the node
/// running its last try stopped answering, or no node can run it.
///
/// # Arguments
///
/// * `state` - The daemon.
/// * `library` - The library the jobs are in.
/// * `job_ids` - The jobs, such as those a lease sweep failed.
pub async fn alert_lost_jobs(state: &AppState, library: &LibraryStore, job_ids: &[String]) {
    for job_id in job_ids {
        alert_failed_job(state, library, job_id, JobFailure::Other).await;
    }
}

/// The plugin a job works with, by any reference [`PluginNames`] knows.
fn plugin_reference(job: &JobRecord) -> Option<&str> {
    let payload = &job.payload;
    [
        &payload.plugin_instance_id,
        &payload.integration_id,
        &payload.plugin_id,
    ]
    .into_iter()
    .find_map(|reference| reference.as_deref().filter(|r| !r.is_empty()))
}

/// The alert for a job that failed for good.
///
/// # Arguments
///
/// * `job` - The job.
/// * `plugin` - The name of the plugin it works with, if any.
/// * `failure` - Why it failed.
///
/// # Returns
///
/// The alert, or `None` for a job no one is told about: a notification that
/// could not be sent would raise another, and the delivery log has it.
fn alert_for(
    job: &JobRecord,
    plugin: Option<&str>,
    failure: JobFailure,
) -> Option<NewNotification> {
    let work = work_name(job.kind)?;
    let signed_out = job.kind == JobKind::Scan && failure == JobFailure::SignInRefused;
    let (type_id, title, text, link_path) = if signed_out {
        (
            STORE_SIGN_IN_EXPIRED_NOTIFICATION_TYPE,
            format!(
                "{} needs signing in again",
                plugin.unwrap_or("A store account")
            ),
            "The store turned down the saved sign-in of an account, so new books from it are \
             not found. Whoever connected the account can sign in again under Accounts.",
            "/accounts",
        )
    } else {
        (
            JOB_FAILED_NOTIFICATION_TYPE,
            format!("{work} failed"),
            "Bookclerk gave up on it. Activity says what went wrong. Further failures of \
             this kind stay quiet for a day.",
            "/activity",
        )
    };
    let host_type = host_notification_type(type_id)?;
    let fields = plugin
        .map(|name| NotificationField {
            name: "Plugin".into(),
            value: name.into(),
        })
        .into_iter()
        .collect();
    let group = format!(
        "{type_id}:{}:{}",
        job.kind.as_str(),
        plugin_reference(job).unwrap_or_default()
    );
    Some(NewNotification {
        notification_type: host_type.id.into(),
        audience: host_type.audience,
        severity: host_type.severity,
        title,
        text: text.into(),
        link_path: Some(link_path.into()),
        fields,
        group_key: Some(group),
        alert_action: NotificationAlertAction::None,
        alert_key: None,
        source: String::new(),
        patron: None,
    })
}

/// What a kind of job does, as the start of "… failed", in the words the
/// Activity page uses (`ui/src/lib/activity.ts`); `None` for a kind that
/// raises no alert.
fn work_name(kind: JobKind) -> Option<&'static str> {
    Some(match kind {
        JobKind::Scan => "A store scan",
        JobKind::Acquire => "A download",
        JobKind::ListenSync => "The listening sync",
        JobKind::IntegrationScan => "An integration's library scan",
        JobKind::PluginCopy => "Copying a file",
        JobKind::PluginScheduled => "A plugin's scheduled run",
        JobKind::DiscoverCandidates => "The search for suggestions",
        JobKind::DiscoverFeed => "Arranging Discover's shelves",
        JobKind::DiscoverRequestQueue => "Ranking everyone's wishes",
        JobKind::IntakeDrain => "Looking up new wishes",
        JobKind::CatalogFill => "Filling in series and people",
        JobKind::FollowCheck => "Checking followed series and people",
        JobKind::ShowRefresh => "Looking for new episodes",
        JobKind::DiscoverEmbed => "Reading what the books are about",
        JobKind::CacheSweep => "Clearing out old pictures",
        JobKind::SearchIndexRebuild => "Rebuilding the search index",
        JobKind::LibraryIndexRebuild => "Rebuilding the library's list",
        JobKind::BranchRequest => "Sending a book from a branch",
        JobKind::IngestBatch => "Adding uploads",
        JobKind::ChapterAlign => "Matching chapters to a book",
        JobKind::FileProbe => "Inspecting stored files",
        JobKind::FileFingerprint => "Fingerprinting stored audio",
        JobKind::Transcribe => "Transcribing stored audio",
        JobKind::EditionLookup => "Matching editions to books",
        JobKind::EditionMatch => "Looking up book details",
        JobKind::PassageLookup => "Reading plot summaries",
        JobKind::PersonLookup => "Reading about authors and narrators",
        JobKind::PersonalSync => "Syncing a reading state with a store",
        // The delivery log keeps failed sends, and an alert about one would
        // fail the same way.
        JobKind::NotifySend => return None,
        JobKind::Invalid => return None,
    })
}

#[cfg(test)]
#[path = "job_alerts_tests.rs"]
mod tests;
