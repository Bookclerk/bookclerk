//! The request-queue entry a wish joins, as a client names it.
//!
//! A row of the shared request queue is a work and the kind of recording
//! its wishes name ([`GlobalQueueEntry`]). A patron who joins one sends
//! that pair back, so the server can take the edition from the entry's own
//! open wishes instead of working the book out again from its text.
//!
//! The pair is untrusted input. It only selects among the entries the
//! server itself read: nothing of it is stored.

use serde::de::value::MapAccessDeserializer;
use serde::de::{Deserializer, Error as _, MapAccess, Visitor};
use serde::{Deserialize, Serialize};

use crate::{GlobalQueueEntry, RecordingKind, RecordingTrack};

/// Longest work id a request may name, in bytes; the ids the library makes
/// are far shorter.
pub const MAX_QUEUE_ENTRY_WORK_ID_BYTES: usize = 256;

/// One entry of the shared request queue: its work and the kind of
/// recording its wishes name.
///
/// The work id is never blank, holds no control character and is at most
/// [`MAX_QUEUE_ENTRY_WORK_ID_BYTES`] long. Both fields are written as
/// `GET /api/request-queue` spells them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, utoipa::ToSchema)]
pub struct QueueEntryRef {
    /// The entry's `work_id`.
    #[schema(example = "5f0c1f0e-6f5b-4a53-9d0c-0d9a3f1b2c4d", max_length = 256)]
    work_id: String,
    /// The entry's `recording`; absent for the entry of wishes that name
    /// no kind of recording.
    #[serde(skip_serializing_if = "Option::is_none")]
    recording: Option<RecordingTrack>,
}

/// Why a named queue entry was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum QueueEntryRefError {
    /// The work id is empty or only white space.
    #[error("queue_entry.work_id must not be blank")]
    BlankWork,
    /// The work id is over [`MAX_QUEUE_ENTRY_WORK_ID_BYTES`].
    #[error("queue_entry.work_id is over {MAX_QUEUE_ENTRY_WORK_ID_BYTES} bytes")]
    LongWork,
    /// The work id holds a control character, which no database column of
    /// ids can.
    #[error("queue_entry.work_id holds a control character")]
    ControlCharacter,
}

impl QueueEntryRef {
    /// Names the entry of `work_id` in `recording`.
    ///
    /// # Arguments
    ///
    /// * `work_id` - The entry's work.
    /// * `recording` - The kind of recording its wishes name, or `None`
    ///   for the entry of wishes naming none.
    ///
    /// # Errors
    ///
    /// [`QueueEntryRefError`] when `work_id` cannot be the id of a work.
    pub fn new(
        work_id: String,
        recording: Option<RecordingTrack>,
    ) -> Result<Self, QueueEntryRefError> {
        if work_id.len() > MAX_QUEUE_ENTRY_WORK_ID_BYTES {
            return Err(QueueEntryRefError::LongWork);
        }
        if work_id.trim().is_empty() {
            return Err(QueueEntryRefError::BlankWork);
        }
        if work_id.chars().any(char::is_control) {
            return Err(QueueEntryRefError::ControlCharacter);
        }
        Ok(Self { work_id, recording })
    }

    /// The work the entry is for.
    #[must_use]
    pub fn work_id(&self) -> &str {
        &self.work_id
    }

    /// The kind of recording the entry's wishes name.
    #[must_use]
    pub fn recording(&self) -> Option<&RecordingTrack> {
        self.recording.as_ref()
    }

    /// Finds the entry this names among `queue`.
    ///
    /// The work and the recording are compared field by field, never as an
    /// entry key, so no spelling of a work id can stand for another entry.
    /// The entry of wishes naming no recording can meanwhile have joined
    /// the work's one tracked entry; that entry then answers for it.
    ///
    /// # Arguments
    ///
    /// * `queue` - Open queue entries, at least all of the named work's.
    ///
    /// # Returns
    ///
    /// The entry, or `None` when the queue holds it no longer.
    #[must_use]
    pub fn find<'a>(&self, queue: &'a [GlobalQueueEntry]) -> Option<&'a GlobalQueueEntry> {
        let of_work = || queue.iter().filter(|entry| entry.work_id == self.work_id);
        of_work()
            .find(|entry| entry.recording == self.recording)
            .or_else(|| of_work().find(|entry| self.recording.is_none() && !entry.own_track_only))
    }
}

/// A JSON object read as `T`; a positional array, which a derived struct
/// would also take, is refused.
struct ObjectOf<T>(T);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for ObjectOf<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        /// Hands an object's fields to `T`.
        struct Fields<T>(std::marker::PhantomData<T>);

        impl<'de, T: Deserialize<'de>> Visitor<'de> for Fields<T> {
            type Value = T;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("an object")
            }

            fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<T, A::Error> {
                T::deserialize(MapAccessDeserializer::new(map))
            }
        }

        deserializer
            .deserialize_map(Fields(std::marker::PhantomData))
            .map(Self)
    }
}

/// The entry's fields as sent, before its work id is checked.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SentEntry {
    /// The entry's work.
    work_id: String,
    /// The kind of recording its wishes name.
    #[serde(default)]
    recording: Option<ObjectOf<SentTrack>>,
}

/// A [`RecordingTrack`] as sent, with no other fields.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SentTrack {
    /// How the recording realises the work.
    kind: RecordingKind,
    /// True for an abridged recording.
    abridged: bool,
    /// The recording's language, when a store said.
    #[serde(default)]
    language: Option<String>,
}

impl<'de> Deserialize<'de> for QueueEntryRef {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let ObjectOf(sent) = ObjectOf::<SentEntry>::deserialize(deserializer)?;
        let recording = sent.recording.map(|ObjectOf(track)| RecordingTrack {
            kind: track.kind,
            abridged: track.abridged,
            language: track.language,
        });
        Self::new(sent.work_id, recording).map_err(D::Error::custom)
    }
}
