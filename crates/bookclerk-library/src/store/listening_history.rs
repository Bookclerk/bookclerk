//! Listening sessions an integration keeps (an Audiobookshelf server's),
//! read into the hours the stats count.
//!
//! The plugin answers pages behind its own cursor, and this library keeps
//! the cursor, so each sync asks for what is new. A session is stored only
//! when its listener is linked to a patron and its book is in the library.
//! Neither has to be true when it is first read, so the whole history is
//! read again when someone is linked, and every
//! [`REREAD_AFTER_DAYS`] days for books that came later. Reading a session
//! again writes nothing unless it changed.

use std::collections::BTreeMap;

use chrono::{DateTime, TimeDelta, Utc};
use sea_orm::sea_query::{Expr, ExprTrait as _, SimpleExpr};
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, QueryOrder, QuerySelect};
use sha2::{Digest as _, Sha256};

use super::listening_stats::OutsideSession;
use super::{now_str, LibraryStore};
use crate::entities::{listening_history_reads, listening_slots, portal_identities};
use crate::error::{LibraryError, Result};
use crate::store_support::paging::{in_chunk, read_shrinking_with_tail, result_page};
use crate::store_support::{batch, read_paged};

/// Days after which an integration's whole history is read again.
const REREAD_AFTER_DAYS: i64 = 7;

/// Which of a provider's users are patrons of this library.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HistoryPeople {
    /// `users.id` by the provider's id for the person.
    pub patrons: BTreeMap<String, i64>,
    /// Digest of [`Self::patrons`]; another one means someone was
    /// linked since.
    digest: String,
}

/// How far one integration's history was read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryRead {
    /// The plugin's mark to ask from; empty for the beginning.
    pub cursor: String,
    /// Who was linked when this pass began.
    people: String,
    /// When this pass over the whole history began.
    since: DateTime<Utc>,
}

/// What is stored of one session for one patron.
#[derive(Debug, Clone, PartialEq, Eq, sea_orm::FromQueryResult)]
struct StoredSession {
    /// `listening_slots.session_id`.
    session_id: String,
    /// The listener.
    user_id: i64,
    /// What played.
    edition_id: String,
    /// Its first quarter hour.
    first_slot: i64,
    /// Its last.
    last_slot: i64,
    /// Milliseconds in all of them.
    listened: i64,
}

impl StoredSession {
    /// What `session` would be stored as under `key`; `None` when it holds
    /// no time.
    fn of(key: &str, session: &OutsideSession<'_>, now: DateTime<Utc>) -> Option<Self> {
        let slots = session.slots(now);
        Some(Self {
            session_id: key.to_owned(),
            user_id: session.user_id,
            edition_id: session.edition_id.to_owned(),
            first_slot: slots.iter().map(|(slot, _)| *slot).min()?,
            last_slot: slots.iter().map(|(slot, _)| *slot).max()?,
            listened: slots.iter().map(|(_, ms)| *ms).sum(),
        })
    }
}

impl LibraryStore {
    /// Which users of a provider are linked to patrons.
    ///
    /// # Arguments
    ///
    /// * `provider` - The integration id.
    ///
    /// # Errors
    ///
    /// Returns the read error.
    pub async fn listening_history_people(&self, provider: &str) -> Result<HistoryPeople> {
        use portal_identities::Column as I;
        let patrons: BTreeMap<String, i64> = read_paged(
            self,
            portal_identities::Entity::find()
                .filter(I::Provider.eq(provider))
                .filter(I::UserId.is_not_null()),
            None,
        )
        .await?
        .into_iter()
        .filter_map(|identity| Some((identity.external_user_id, identity.user_id?)))
        .collect();
        let mut digest = Sha256::new();
        for (external, user) in &patrons {
            digest.update(external.as_bytes());
            digest.update([0]);
            digest.update(user.to_be_bytes());
        }
        Ok(HistoryPeople {
            digest: digest
                .finalize()
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect(),
            patrons,
        })
    }

    /// Where to read an integration's history from now: on from the last
    /// page stored, or from the beginning when it is time to read all of it
    /// again.
    ///
    /// # Arguments
    ///
    /// * `provider` - The integration id.
    /// * `people` - Who is linked now.
    ///
    /// # Errors
    ///
    /// Returns the read error.
    pub async fn listening_history_read(
        &self,
        provider: &str,
        people: &HistoryPeople,
    ) -> Result<HistoryRead> {
        let now = Utc::now();
        let stored = listening_history_reads::Entity::find_by_id(provider)
            .one(self.db())
            .await?;
        let going_on = stored.and_then(|row| {
            let since = DateTime::parse_from_rfc3339(&row.since)
                .ok()?
                .with_timezone(&Utc);
            let recent = since <= now && now - since < TimeDelta::days(REREAD_AFTER_DAYS);
            (recent && row.people == people.digest).then_some(HistoryRead {
                cursor: row.cursor,
                people: row.people,
                since,
            })
        });
        Ok(going_on.unwrap_or_else(|| HistoryRead {
            cursor: String::new(),
            people: people.digest.clone(),
            since: now,
        }))
    }

    /// Records that a page is stored, with the mark to ask from next.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn save_listening_history_read(
        &self,
        provider: &str,
        read: &HistoryRead,
    ) -> Result<()> {
        let now = now_str();
        let since = read.since.to_rfc3339();
        let statements = vec![
            batch::exec(
                "INSERT OR IGNORE INTO listening_history_reads (provider, since, updated_at) \
                 VALUES (?, ?, ?)",
                vec![
                    batch::text(provider),
                    batch::text(&since),
                    batch::text(&now),
                ],
            ),
            batch::exec(
                "UPDATE listening_history_reads SET cursor = ?, people = ?, since = ?, \
                 updated_at = ? WHERE provider = ?",
                vec![
                    batch::text(&read.cursor),
                    batch::text(&read.people),
                    batch::text(&since),
                    batch::text(&now),
                    batch::text(provider),
                ],
            ),
        ];
        let operation_id = format!("listening-history-{}", uuid::Uuid::new_v4().simple());
        self.execute_host_batch(batch::request(&operation_id, statements))
            .await?;
        Ok(())
    }

    /// Stores one page of an integration's sessions, writing only the ones
    /// that are new or changed.
    ///
    /// # Arguments
    ///
    /// * `sessions` - The page, each with the integration as its source.
    ///
    /// # Returns
    ///
    /// How many were written.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn record_history_sessions(&self, sessions: &[OutsideSession<'_>]) -> Result<usize> {
        let now = Utc::now();
        let keyed: BTreeMap<String, &OutsideSession<'_>> = sessions
            .iter()
            .filter_map(|session| Some((session.key()?, session)))
            .collect();
        let keys: Vec<String> = keyed.keys().cloned().collect();
        let mut stored: BTreeMap<(String, i64), Vec<StoredSession>> = BTreeMap::new();
        for row in self.stored_sessions(&keys).await? {
            stored
                .entry((row.session_id.clone(), row.user_id))
                .or_default()
                .push(row);
        }
        let changed: Vec<OutsideSession<'_>> = keyed
            .into_iter()
            .filter(|(key, session)| {
                let before = stored
                    .remove(&(key.clone(), session.user_id))
                    .unwrap_or_default();
                // A session on two editions is two rows, and is written
                // again as one.
                match (
                    before.as_slice(),
                    StoredSession::of(key, session, now),
                ) {
                    ([], None) => false,
                    ([before], Some(after)) => *before != after,
                    _ => true,
                }
            })
            .map(|(_, session)| session.clone())
            .collect();
        self.record_outside_sessions(&changed).await
    }

    /// What is stored of sessions, by session, listener and edition.
    ///
    /// # Errors
    ///
    /// Returns the read error.
    async fn stored_sessions(&self, keys: &[String]) -> Result<Vec<StoredSession>> {
        use listening_slots::Column as S;
        let slot = || -> SimpleExpr { Expr::col(S::Slot).into() };
        let mut out = Vec::new();
        for part in keys.chunks(in_chunk(self, 8)) {
            let select = listening_slots::Entity::find()
                .select_only()
                .column(S::SessionId)
                .column(S::UserId)
                .column(S::EditionId)
                .expr_as(slot().min(), "first_slot")
                .expr_as(slot().max(), "last_slot")
                .expr_as(Expr::col(S::ListenedMs).sum(), "listened")
                .filter(S::SessionId.is_in(part.iter().cloned()))
                .group_by(S::SessionId)
                .group_by(S::UserId)
                .group_by(S::EditionId)
                .order_by_asc(S::SessionId)
                .order_by_asc(S::UserId)
                .order_by_asc(S::EditionId);
            out.extend(
                read_shrinking_with_tail(
                    u64::try_from(result_page(self)).unwrap_or(1),
                    None,
                    |_, last: Option<&StoredSession>, n| {
                        let mut select = select.clone();
                        if let Some(last) = last {
                            select = select.filter(
                                S::SessionId
                                    .gt(last.session_id.clone())
                                    .or(S::SessionId
                                        .eq(last.session_id.clone())
                                        .and(S::UserId.gt(last.user_id)))
                                    .or(S::SessionId
                                        .eq(last.session_id.clone())
                                        .and(S::UserId.eq(last.user_id))
                                        .and(S::EditionId.gt(last.edition_id.clone()))),
                            );
                        }
                        async move {
                            select
                                .limit(n)
                                .into_model::<StoredSession>()
                                .all(self.db())
                                .await
                                .map_err(LibraryError::Orm)
                        }
                    },
                )
                .await?,
            );
        }
        Ok(out)
    }
}

impl HistoryRead {
    /// The same pass after another page, whose reply named `cursor`.
    #[must_use]
    pub fn after(self, cursor: String) -> Self {
        Self { cursor, ..self }
    }
}
