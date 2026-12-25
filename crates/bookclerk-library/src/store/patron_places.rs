//! How far the patrons of one library are in the same book, so the player
//! can show what is safe to talk about (`docs/server/playback.md`).
//!
//! What this module reads is what one patron may be shown: the furthest
//! place each active patron has heard in any edition of a work
//! ([`FurthestHeard`]), without the ones who hide their place. Each patron
//! chooses for themselves (`patron_sharing`), and the choice is mutual, so
//! the reader's own choice is checked here too. The library-wide switch
//! (`bookclerk_control_plane::patron_sharing`) and the reader's patron scope
//! are the caller's to check first.
//!
//! Places are on each edition's own timeline: comparing two editions by
//! their chapters is the caller's, which knows the chapters they play.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};

use super::library_model::{find_chunked_by, find_chunked_paged, find_chunked_paged_by};
use super::playback::{map_furthest, FurthestHeard, READING_AFTER_MS};
use super::{now_str, LibraryStore};
use crate::entities::{
    edition_progress, editions, expressions, patron_sharing, playback_furthest, portal_identities,
    user_title_state, users,
};
use crate::error::Result;
use crate::models::UserStatus;
use crate::store_support::{batch, bump, read_paged, LiveTopic};

/// How one edition tells its book, which decides whether its chapters can
/// be compared with another edition's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Telling {
    /// The expression the edition releases: editions of one expression are
    /// the same recording.
    pub expression_id: String,
    /// The expression's kind (`narration`, `dramatisation`, …).
    pub kind: String,
    /// `unknown`, `unabridged` or `abridged`.
    pub abridgement: String,
}

impl Telling {
    /// Whether chapter n of one telling is chapter n of the other, as far
    /// as the catalog says: the same recording, or two of one kind neither
    /// of which is abridged or dramatised. The chapter lists must also have
    /// the same length, which the caller checks.
    #[must_use]
    pub fn tells_the_same_chapters(&self, other: &Self) -> bool {
        let whole =
            |telling: &Self| telling.abridgement != "abridged" && telling.kind != "dramatisation";
        self.expression_id == other.expression_id
            || (self.kind == other.kind && whole(self) && whole(other))
    }
}

/// The furthest place one patron has heard in one edition of the work, in
/// one language of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditionPlace {
    /// The edition.
    pub edition_id: String,
    /// The furthest place heard, on the timeline of the copy it was heard
    /// on.
    pub furthest: FurthestHeard,
}

/// One thing a patron may show the others or hide, each with its own
/// choice in `patron_sharing`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PatronShare {
    /// Where they are in a book.
    Places,
    /// The reviews they wrote.
    Reviews,
    /// Their listening: how much, when and what.
    Stats,
}

impl PatronShare {
    /// The column of `patron_sharing` that holds the choice.
    fn column(self) -> patron_sharing::Column {
        match self {
            Self::Places => patron_sharing::Column::Places,
            Self::Reviews => patron_sharing::Column::Reviews,
            Self::Stats => patron_sharing::Column::Stats,
        }
    }

    /// The statement that stores a choice: its value, the time and the
    /// patron.
    fn update(self) -> &'static str {
        match self {
            Self::Places => {
                "UPDATE patron_sharing SET places = ?, updated_at = ? WHERE user_id = ?"
            }
            Self::Reviews => {
                "UPDATE patron_sharing SET reviews = ?, updated_at = ? WHERE user_id = ?"
            }
            Self::Stats => {
                "UPDATE patron_sharing SET stats = ?, updated_at = ? WHERE user_id = ?"
            }
        }
    }
}

/// Who a patron is to the others: a name and what their picture is made
/// from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatronFace {
    /// The patron (`users.id`).
    pub user_id: i64,
    /// Their display name; `None` without one. A sign-in name is never
    /// told to other patrons.
    pub name: Option<String>,
    /// Their picture choice, as stored (`users.avatar_source`).
    pub avatar_source: Option<String>,
    /// SHA-256 of their email, which names their Gravatar.
    pub gravatar_hash: Option<String>,
    /// The picture of the identity they chose, or of their first linked
    /// identity that has one.
    pub picture_url: Option<String>,
}

/// One patron who has started the work.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatronPlace {
    /// Who.
    pub face: PatronFace,
    /// Whether they have finished the work, in any edition or elsewhere.
    pub finished: bool,
    /// Where they are in each edition and language they have started;
    /// empty for one who only finished it elsewhere.
    pub places: Vec<EditionPlace>,
}

/// The patrons in a work, and how each edition they play tells it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WorkPlaces {
    /// The patrons who have started it, the reader included, by user id.
    pub patrons: Vec<PatronPlace>,
    /// How each edition of the work tells it, by edition id.
    pub tellings: BTreeMap<String, Telling>,
}

impl LibraryStore {
    /// Whether a patron shows one thing to the other patrons, and so sees
    /// theirs. A patron who never chose does.
    ///
    /// # Arguments
    ///
    /// * `user_id` - The patron.
    /// * `share` - What would be shown.
    ///
    /// # Errors
    ///
    /// Returns the read error; callers show nobody then.
    pub async fn shares(&self, user_id: i64, share: PatronShare) -> Result<bool> {
        Ok(!self.hiding(share, &[user_id]).await?.contains(&user_id))
    }

    /// Stores what a patron shows the others, all of it or none, and tells
    /// open pages to read again.
    ///
    /// # Arguments
    ///
    /// * `user_id` - The patron.
    /// * `choices` - Each thing chosen about; false hides it from the
    ///   others, and theirs from the patron. One left out keeps its choice.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn set_shares(&self, user_id: i64, choices: &[(PatronShare, bool)]) -> Result<()> {
        if choices.is_empty() {
            return Ok(());
        }
        let now = now_str();
        // The columns left out start on.
        let mut statements = vec![batch::exec(
            "INSERT OR IGNORE INTO patron_sharing (user_id, updated_at) \
             SELECT ?, ? WHERE EXISTS (SELECT 1 FROM users WHERE id = ?)",
            vec![
                batch::int(user_id),
                batch::text(&now),
                batch::int(user_id),
            ],
        )];
        statements.extend(choices.iter().map(|(share, shares)| {
            batch::exec(
                share.update(),
                vec![
                    batch::int(i64::from(*shares)),
                    batch::text(&now),
                    batch::int(user_id),
                ],
            )
        }));
        statements.push(bump(LiveTopic::Playback));
        let operation_id = format!("patron-sharing-{}", uuid::Uuid::new_v4());
        self.execute_host_batch(batch::request(&operation_id, statements))
            .await?;
        Ok(())
    }

    /// Which of `among` hide one thing from the other patrons.
    ///
    /// # Errors
    ///
    /// Returns the read error.
    pub(super) async fn hiding(
        &self,
        share: PatronShare,
        among: &[i64],
    ) -> Result<BTreeSet<i64>> {
        Ok(
            find_chunked_by::<_, patron_sharing::Entity, _>(self, among, 1, |part| {
                patron_sharing::Entity::find()
                    .filter(patron_sharing::Column::UserId.is_in(part.iter().copied()))
                    .filter(share.column().eq(0))
            })
            .await?
            .into_iter()
            .map(|row| row.user_id)
            .collect(),
        )
    }

    /// Every patron who has started a work and shows their place, the reader
    /// included, with the furthest place each has heard in every edition of
    /// it.
    ///
    /// Started means the first minute of the recording (`READING_AFTER_MS`)
    /// is behind their furthest place, at any speed, or finished. The
    /// shelves count the time spent listening instead, which a place from a
    /// store or a linked library does not carry. Only active patrons count,
    /// and nobody is answered to a reader who hides their own place.
    ///
    /// # Arguments
    ///
    /// * `reader` - Who asks.
    /// * `work_id` - The work.
    ///
    /// # Errors
    ///
    /// Returns the read error.
    pub async fn patron_places(&self, reader: i64, work_id: &str) -> Result<WorkPlaces> {
        if !self.shares(reader, PatronShare::Places).await? {
            return Ok(WorkPlaces::default());
        }
        let tellings = self.tellings_of_work(work_id).await?;
        let edition_ids: Vec<String> = tellings.keys().cloned().collect();
        let started = i64::try_from(READING_AFTER_MS).unwrap_or(i64::MAX);
        let heard = find_chunked_paged::<playback_furthest::Entity, _>(
            self,
            &edition_ids,
            &[
                playback_furthest::Column::EditionId,
                playback_furthest::Column::UserId,
                playback_furthest::Column::Language,
            ],
            |part| {
                playback_furthest::Entity::find()
                    .filter(playback_furthest::Column::EditionId.is_in(part.iter().cloned()))
                    .filter(playback_furthest::Column::FurthestMs.gte(started))
            },
        )
        .await?;
        let completed = find_chunked_paged::<edition_progress::Entity, _>(
            self,
            &edition_ids,
            &[
                edition_progress::Column::EditionId,
                edition_progress::Column::UserId,
            ],
            |part| {
                edition_progress::Entity::find()
                    .filter(edition_progress::Column::EditionId.is_in(part.iter().cloned()))
                    .filter(edition_progress::Column::IsFinished.eq(1))
            },
        )
        .await?;
        // Someone who finished the book elsewhere (another app, or by
        // marking it) has a place too: the end.
        let mut finished: BTreeSet<i64> = read_paged(
            self,
            user_title_state::Entity::find()
                .filter(user_title_state::Column::WorkId.eq(work_id))
                .filter(user_title_state::Column::IsFinished.eq(1)),
            None,
        )
        .await?
        .into_iter()
        .map(|row| row.user_id)
        .collect();
        finished.extend(completed.into_iter().map(|row| row.user_id));
        let mut places: BTreeMap<i64, Vec<EditionPlace>> =
            finished.iter().map(|id| (*id, Vec::new())).collect();
        for row in heard {
            places.entry(row.user_id).or_default().push(EditionPlace {
                edition_id: row.edition_id.clone(),
                furthest: map_furthest(row),
            });
        }
        let ids: Vec<i64> = places.keys().copied().collect();
        let patrons = self
            .patrons_shown_to(reader, PatronShare::Places, &ids)
            .await?
            .into_iter()
            .map(|face| PatronPlace {
                finished: finished.contains(&face.user_id),
                places: places.remove(&face.user_id).unwrap_or_default(),
                face,
            })
            .collect();
        Ok(WorkPlaces { patrons, tellings })
    }

    /// Which of `among` a patron may be shown, for one thing patrons share:
    /// the active ones who do not hide it, or nobody when the reader hides
    /// theirs. The library-wide switch is the caller's to check first.
    ///
    /// # Arguments
    ///
    /// * `reader` - Who asks; kept in the answer when they are in `among`.
    /// * `share` - What would be shown.
    /// * `among` - The patrons (`users.id`) in question.
    ///
    /// # Returns
    ///
    /// Who they are, by user id.
    ///
    /// # Errors
    ///
    /// Returns the read error.
    pub async fn patrons_shown_to(
        &self,
        reader: i64,
        share: PatronShare,
        among: &[i64],
    ) -> Result<Vec<PatronFace>> {
        let mut asked: Vec<i64> = among.to_vec();
        asked.push(reader);
        asked.sort_unstable();
        asked.dedup();
        let hidden = self.hiding(share, &asked).await?;
        if hidden.contains(&reader) {
            return Ok(Vec::new());
        }
        let mut shown: Vec<i64> = among
            .iter()
            .copied()
            .filter(|id| !hidden.contains(id))
            .collect();
        shown.sort_unstable();
        shown.dedup();
        let mut people = find_chunked_by::<_, users::Entity, _>(self, &shown, 1, |part| {
            users::Entity::find()
                .filter(users::Column::Id.is_in(part.iter().copied()))
                .filter(users::Column::Status.eq(UserStatus::Active.as_str()))
        })
        .await?;
        people.sort_by_key(|user| user.id);
        let mut pictures = self.pictures_of_users(&shown).await?;
        Ok(people
            .into_iter()
            .map(|user| {
                let own = pictures.remove(&user.id).unwrap_or_default();
                face(user, &own)
            })
            .collect())
    }

    /// How each edition of a work tells it, by edition id.
    async fn tellings_of_work(&self, work_id: &str) -> Result<BTreeMap<String, Telling>> {
        let expressions: HashMap<String, Telling> = read_paged(
            self,
            expressions::Entity::find().filter(expressions::Column::WorkId.eq(work_id)),
            None,
        )
        .await?
        .into_iter()
        .map(|row| {
            let telling = Telling {
                expression_id: row.id.clone(),
                kind: row.kind,
                abridgement: row.abridgement,
            };
            (row.id, telling)
        })
        .collect();
        let ids: Vec<String> = expressions.keys().cloned().collect();
        let rows = find_chunked_paged::<editions::Entity, _>(
            self,
            &ids,
            &[editions::Column::Id],
            |part| {
                editions::Entity::find()
                    .filter(editions::Column::ExpressionId.is_in(part.iter().cloned()))
            },
        )
        .await?;
        Ok(rows
            .into_iter()
            .filter_map(|row| Some((row.id, expressions.get(&row.expression_id)?.clone())))
            .collect())
    }

    /// The pictures the identity providers gave for each of `ids`, as
    /// `(identity id, URL)` in identity order.
    pub(super) async fn pictures_of_users(&self, ids: &[i64]) -> Result<HashMap<i64, Vec<(i64, String)>>> {
        let mut pictures: HashMap<i64, Vec<(i64, String)>> = HashMap::new();
        let rows = find_chunked_paged_by::<_, portal_identities::Entity, _>(
            self,
            ids,
            &[portal_identities::Column::Id],
            |part: &[i64]| {
                portal_identities::Entity::find()
                    .filter(portal_identities::Column::UserId.is_in(part.iter().copied()))
                    .filter(portal_identities::Column::PictureUrl.is_not_null())
            },
        )
        .await?;
        for row in rows {
            if let (Some(user_id), Some(url)) = (row.user_id, row.picture_url) {
                if !url.trim().is_empty() {
                    pictures.entry(user_id).or_default().push((row.id, url));
                }
            }
        }
        Ok(pictures)
    }
}

/// Who a user is to the other patrons.
///
/// # Arguments
///
/// * `user` - The user.
/// * `pictures` - Their identities' pictures, as `(identity id, URL)`.
fn face(user: users::Model, pictures: &[(i64, String)]) -> PatronFace {
    PatronFace {
        user_id: user.id,
        name: user.display_name.filter(|name| !name.trim().is_empty()),
        picture_url: chosen_picture(user.avatar_source.as_deref(), pictures)
            .map(|(_, url)| url.clone()),
        avatar_source: user.avatar_source,
        gravatar_hash: user
            .email
            .as_deref()
            .map(str::trim)
            .filter(|email| !email.is_empty())
            .map(crate::gravatar_hash),
    }
}

/// The identity picture a patron's stored choice names, or their first one
/// when the choice names none.
///
/// # Arguments
///
/// * `source` - The stored choice (`sso:<identity id>`, `upload`, …).
/// * `pictures` - Their identities' pictures, as `(identity id, URL)`.
pub(super) fn chosen_picture<'a>(
    source: Option<&str>,
    pictures: &'a [(i64, String)],
) -> Option<&'a (i64, String)> {
    let chosen = source
        .and_then(|source| source.strip_prefix("sso:"))
        .and_then(|id| id.parse::<i64>().ok());
    pictures
        .iter()
        .find(|(id, _)| Some(*id) == chosen)
        .or_else(|| pictures.first())
}
