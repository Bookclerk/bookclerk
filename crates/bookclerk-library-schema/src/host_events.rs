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

/// Prefix of the event types only the host may read. A plugin's manifest
/// cannot name a type with a colon, so no plugin can subscribe to one, and
/// `EVENTS.read` never returns one.
pub const HOST_ONLY_PREFIX: &str = "host:";

/// A patron who allows it visited a page a message or a shelf showed them.
/// Host only: what a person looked at is not shared with plugins.
///
/// Payload: `userId`, whose suggestions may have changed. What they visited
/// is only in the records they can delete.
pub const RECOMMENDATION_VISITED: &str = "host:recommendation_visited";
/// A visit was followed by a wish, an acquisition or listening. Host only.
///
/// Payload: `kind` (`wishlist`, `acquisition`, `started` or `finished`),
/// `surface` (`email` or `discover`), `campaign` and `run`. It names nobody.
pub const RECOMMENDATION_CONVERTED: &str = "host:recommendation_converted";

/// Every event type a plugin may subscribe to, in the order the documentation lists them.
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

/// Top-level payload key a plugin puts everything under that says who its
/// own event is about.
pub const PLUGIN_EVENT_IDENTITY_KEY: &str = "identity";

/// The top-level payload keys of an event that say who it is about: the
/// patron, the store account or the holder.
///
/// A subscriber without the event's `.identity` consent scope gets the event
/// without them ([`payload_without_identity`]). A type that is not in
/// [`ALL`] is a plugin's own event, which names people only under
/// [`PLUGIN_EVENT_IDENTITY_KEY`].
#[must_use]
pub fn identity_fields(event_type: &str) -> &'static [&'static str] {
    match event_type {
        BOOK_QUEUED
        | BOOK_DOWNLOAD_STARTED
        | BOOK_ACQUIRED
        | BOOK_ACQUIRE_FAILED
        | BOOK_ACQUIRE_RESET => &["accountId"],
        HOLDING_ADDED | HOLDING_REMOVED | HOLDING_ACCESS_ENDED | HOLDING_ACCESS_RESTORED => {
            &["holder", "holdingId"]
        }
        WISHLIST_ADDED | WISHLIST_UPDATED | WISHLIST_REMOVED => &["identityId", "userId"],
        FOLLOW_ADDED | FOLLOW_UPDATED | FOLLOW_REMOVED => &["subjectKey"],
        PROGRESS_SYNCED => &["identityIds"],
        PROGRESS_STARTED
        | PROGRESS_UPDATED
        | PROGRESS_FINISHED
        | READING_STATUS_CHANGED
        | RATING_SAVED
        | RATING_REMOVED
        | REVIEW_SAVED
        | REVIEW_REMOVED => &["userId"],
        EDITION_LINKED | EDITION_UPDATED | INGEST_BATCH_FINISHED => &[],
        _ => &[PLUGIN_EVENT_IDENTITY_KEY],
    }
}

/// Payload keys that hold free text, where a store's error message can
/// mention the account it was about.
const FREE_TEXT_FIELDS: [&str; 2] = ["reason", "detail"];

/// What free text shows in place of an account id.
const HIDDEN_ACCOUNT: &str = "[account]";

/// An event's payload without who it is about.
///
/// Removes the [`identity_fields`] and hides `account_id` in free text. The
/// keys are gone rather than `null`, so a plugin can tell "not allowed" from
/// "nobody".
///
/// # Arguments
///
/// * `event_type` - The event's type.
/// * `account_id` - The account on the event's envelope; may be empty.
/// * `payload` - The payload as stored.
///
/// # Returns
///
/// The payload to hand on. A plugin's own event whose payload is an array, a
/// string or a number has no key that names anyone and is handed on as it
/// is. A host event that is no JSON object, or text that is no JSON, cannot
/// be read for names and becomes an empty object.
#[must_use]
pub fn payload_without_identity(event_type: &str, account_id: &str, payload: &str) -> String {
    let mut fields = match serde_json::from_str(payload) {
        Ok(serde_json::Value::Object(fields)) => fields,
        Ok(_) if !ALL.contains(&event_type) => return payload.to_string(),
        Ok(_) | Err(_) => return "{}".into(),
    };
    for key in identity_fields(event_type) {
        fields.remove(*key);
    }
    if !account_id.is_empty() {
        for key in FREE_TEXT_FIELDS {
            if let Some(serde_json::Value::String(text)) = fields.get_mut(key) {
                if text.contains(account_id) {
                    *text = text.replace(account_id, HIDDEN_ACCOUNT);
                }
            }
        }
    }
    serde_json::Value::Object(fields).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reduced(event_type: &str, account: &str, payload: serde_json::Value) -> serde_json::Value {
        serde_json::from_str(&payload_without_identity(
            event_type,
            account,
            &payload.to_string(),
        ))
        .unwrap()
    }

    #[test]
    fn the_fields_that_name_someone_are_removed_and_the_rest_stays() {
        assert_eq!(
            reduced(
                BOOK_ACQUIRE_FAILED,
                "me@example.com",
                serde_json::json!({
                    "editionId": "e1",
                    "accountId": "me@example.com",
                    "reason": "me@example.com may not download this",
                    "asin": null,
                }),
            ),
            serde_json::json!({
                "editionId": "e1",
                "reason": "[account] may not download this",
                "asin": null,
            })
        );
        assert_eq!(
            reduced(
                PROGRESS_FINISHED,
                "",
                serde_json::json!({"userId": 7, "workId": "w", "origin": "patron"}),
            ),
            serde_json::json!({"workId": "w", "origin": "patron"})
        );
    }

    #[test]
    fn a_plugin_event_loses_its_identity_key_only() {
        assert_eq!(
            reduced(
                "price_dropped",
                "acct",
                serde_json::json!({"identity": {"userId": 7}, "userId": 7, "cents": 499}),
            ),
            serde_json::json!({"userId": 7, "cents": 499})
        );
    }

    #[test]
    fn a_payload_without_keys_is_kept_for_a_plugin_event_only() {
        for payload in ["[{\"asin\":\"B01\"}]", "\"sale\"", "7"] {
            assert_eq!(
                payload_without_identity("price_dropped", "", payload),
                payload
            );
            assert_eq!(payload_without_identity(BOOK_ACQUIRED, "", payload), "{}");
        }
        for payload in ["not json", ""] {
            assert_eq!(payload_without_identity("price_dropped", "", payload), "{}");
        }
    }
}
