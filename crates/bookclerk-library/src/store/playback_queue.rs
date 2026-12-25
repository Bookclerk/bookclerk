//! What one person means to hear next (`playback_queue`), and where they
//! have been in an edition (`playback_sessions`), for the player's Up next
//! and History (`docs/server/playback.md`).
//!
//! The queue names books, not editions: the edition is picked when its turn
//! comes, as it is when a person presses Play on the book. The whole list is
//! replaced at once, so two pages that change it leave one of the two lists
//! and never a mix.

use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, QueryOrder};

use super::playback::map_session;
use super::LibraryStore;
use crate::entities::{playback_queue, playback_sessions};
use crate::error::Result;
use crate::store_support::{batch, bump, read_paged, LiveTopic};
use crate::PlaybackSession;

/// Most books one person's queue holds.
pub const MAX_QUEUED_WORKS: usize = 50;

impl LibraryStore {
    /// The books a person put up next, the next one first.
    ///
    /// The reader's patron scope is the caller's to apply.
    ///
    /// # Errors
    ///
    /// Returns the read error.
    pub async fn playback_queue(&self, user_id: i64) -> Result<Vec<String>> {
        use playback_queue::Column as Q;
        let select = playback_queue::Entity::find()
            .filter(Q::UserId.eq(user_id))
            .order_by_asc(Q::Place);
        Ok(read_paged(self, select, None)
            .await?
            .into_iter()
            .map(|row| row.work_id)
            .collect())
    }

    /// Replaces a person's queue.
    ///
    /// # Arguments
    ///
    /// * `user_id` - The person.
    /// * `works` - The books in the order they want them, each once, at
    ///   most [`MAX_QUEUED_WORKS`]; one the library does not know is left
    ///   out.
    ///
    /// # Errors
    ///
    /// Returns the database error; the queue is then as it was.
    pub async fn set_playback_queue(&self, user_id: i64, works: &[String]) -> Result<()> {
        let mut statements = vec![
            // Written first, so two lists sent at once queue on the
            // topic's row and the later one replaces the earlier whole.
            bump(LiveTopic::Playback),
            batch::exec(
                "DELETE FROM playback_queue WHERE user_id = ?",
                vec![batch::int(user_id)],
            ),
        ];
        for (place, work_id) in works.iter().take(MAX_QUEUED_WORKS).enumerate() {
            statements.push(batch::exec(
                "INSERT INTO playback_queue (user_id, work_id, place) \
                 SELECT ?, id, ? FROM works WHERE id = ?",
                vec![
                    batch::int(user_id),
                    batch::int(i64::try_from(place).unwrap_or(i64::MAX)),
                    batch::text(work_id),
                ],
            ));
        }
        let operation_id = format!("playback-queue-{}", uuid::Uuid::new_v4());
        self.execute_host_batch(batch::request(&operation_id, statements))
            .await?;
        Ok(())
    }

    /// The times a person listened to an edition, the latest first.
    ///
    /// # Arguments
    ///
    /// * `user_id` - The person.
    /// * `edition_id` - The edition.
    /// * `limit` - Most to answer.
    ///
    /// # Returns
    ///
    /// Their play sessions in which something was heard; a player that only
    /// loaded the book left no place worth finding again.
    ///
    /// # Errors
    ///
    /// Returns the read error.
    pub async fn listening_history(
        &self,
        user_id: i64,
        edition_id: &str,
        limit: u64,
    ) -> Result<Vec<PlaybackSession>> {
        use playback_sessions::Column as S;
        let select = playback_sessions::Entity::find()
            .filter(S::UserId.eq(user_id))
            .filter(S::EditionId.eq(edition_id))
            .filter(S::ListenedMs.gt(0))
            .order_by_desc(S::UpdatedAt);
        Ok(read_paged(self, select, Some(limit))
            .await?
            .into_iter()
            .map(map_session)
            .collect())
    }
}
