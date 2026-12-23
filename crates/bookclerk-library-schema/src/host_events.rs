//! Names of the domain events only the host publishes about books, people
//! and their reading.
//!
//! An event states one fact, and its name says which: there is no event
//! with a status field a consumer has to filter on. The payloads are
//! described in `docs/plugins/abi.md` (*Host events*). Plugins consume
//! these events and never publish them, so every name here is also in
//! `bookclerk_plugin_manifest::HOST_EVENT_TYPES` and in the lists the
//! TypeScript and Python SDKs check manifests against.

use crate::models::AcquireStatus;

/// A book is waiting to be downloaded.
pub const BOOK_QUEUED: &str = "book_queued";
/// The download of a book began.
pub const BOOK_DOWNLOAD_STARTED: &str = "book_download_started";
/// A book's files are in the library, from a store, an upload or a storage
/// intake. Published once per arrival: a write that repeats one already
/// announced publishes nothing.
pub const BOOK_ACQUIRED: &str = "book_acquired";
/// The last attempt to download a book failed (payload `reason`).
pub const BOOK_ACQUIRE_FAILED: &str = "book_acquire_failed";
/// A book is back to not downloaded, for example because its files are gone.
pub const BOOK_ACQUIRE_RESET: &str = "book_acquire_reset";

/// The event a book's change to acquire state `status` publishes.
#[must_use]
pub const fn acquire_event_type(status: AcquireStatus) -> &'static str {
    match status {
        AcquireStatus::NotAcquired => BOOK_ACQUIRE_RESET,
        AcquireStatus::Queued => BOOK_QUEUED,
        AcquireStatus::Downloading => BOOK_DOWNLOAD_STARTED,
        AcquireStatus::Acquired => BOOK_ACQUIRED,
        AcquireStatus::Error => BOOK_ACQUIRE_FAILED,
    }
}

/// An edition is new here: a listing that names it was read for the first
/// time.
pub const EDITION_LINKED: &str = "edition_linked";
/// What the library knows about an edition changed, such as its credits or
/// its work.
pub const EDITION_UPDATED: &str = "edition_updated";

/// An account, branch or patron holds a listing it did not hold before.
pub const HOLDING_ADDED: &str = "holding_added";
/// A holder no longer holds a listing.
pub const HOLDING_REMOVED: &str = "holding_removed";
/// The store ended a holder's access to a listing it still holds, such as a
/// membership title leaving the catalog.
pub const HOLDING_ACCESS_ENDED: &str = "holding_access_ended";
/// The store gave a holder back the access it had ended.
pub const HOLDING_ACCESS_RESTORED: &str = "holding_access_restored";

/// Someone wished for a book, or opened a wish again that had been removed.
pub const WISHLIST_ADDED: &str = "wishlist_added";
/// An open wish changed: it now names another recording or work, or the
/// stores that sell it and their prices were looked up.
pub const WISHLIST_UPDATED: &str = "wishlist_updated";
/// A wish was withdrawn, or deleted with its user.
pub const WISHLIST_REMOVED: &str = "wishlist_removed";

/// Someone follows a series, author or narrator they did not follow before.
pub const FOLLOW_ADDED: &str = "follow_added";
/// Someone changed how they follow a series, author or narrator.
pub const FOLLOW_UPDATED: &str = "follow_updated";
/// Someone stopped following a series, author or narrator.
pub const FOLLOW_REMOVED: &str = "follow_removed";

/// A patron starts a book.
pub const PROGRESS_STARTED: &str = "progress_started";
/// A listening or reading session ended, or progress was set outright. The
/// position reports of a session that goes on publish nothing.
pub const PROGRESS_UPDATED: &str = "progress_updated";
/// A patron reached the end of a book, or marked it finished.
pub const PROGRESS_FINISHED: &str = "progress_finished";
/// A sync with another server changed how far someone got in a stored row,
/// or which book or person the row names.
///
/// Payload: `provider` (the integration that synced) and `identityIds` (the
/// portal identities whose rows changed, before or after; rows not tied to
/// an identity are not listed).
pub const PROGRESS_SYNCED: &str = "progress_synced";

/// A patron moved a book to another reading shelf, or took it off its shelf.
pub const READING_STATUS_CHANGED: &str = "reading_status_changed";
/// A patron rated a book or changed their rating.
pub const RATING_SAVED: &str = "rating_saved";
/// A patron cleared their rating of a book.
pub const RATING_REMOVED: &str = "rating_removed";
/// A patron wrote or edited a review. The payload never carries its text.
pub const REVIEW_SAVED: &str = "review_saved";
/// A patron deleted their review of a book.
pub const REVIEW_REMOVED: &str = "review_removed";

/// An upload or storage intake batch reached a final state (payload
/// `batchId`, `state`, `source`, `intakeInstance`, `detail`).
pub const INGEST_BATCH_FINISHED: &str = "ingest_batch_finished";

/// Every event type above, in the order the documentation lists them.
pub const ALL: [&str; 27] = [
    BOOK_QUEUED,
    BOOK_DOWNLOAD_STARTED,
    BOOK_ACQUIRED,
    BOOK_ACQUIRE_FAILED,
    BOOK_ACQUIRE_RESET,
    EDITION_LINKED,
    EDITION_UPDATED,
    HOLDING_ADDED,
    HOLDING_REMOVED,
    HOLDING_ACCESS_ENDED,
    HOLDING_ACCESS_RESTORED,
    INGEST_BATCH_FINISHED,
    WISHLIST_ADDED,
    WISHLIST_UPDATED,
    WISHLIST_REMOVED,
    FOLLOW_ADDED,
    FOLLOW_UPDATED,
    FOLLOW_REMOVED,
    PROGRESS_STARTED,
    PROGRESS_UPDATED,
    PROGRESS_FINISHED,
    PROGRESS_SYNCED,
    READING_STATUS_CHANGED,
    RATING_SAVED,
    RATING_REMOVED,
    REVIEW_SAVED,
    REVIEW_REMOVED,
];
