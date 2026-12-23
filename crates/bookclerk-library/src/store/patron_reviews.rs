//! Every patron's written review of a work, for the book page's "From
//! patrons of this library".
//!
//! Only written reviews are shared. A patron who only gave stars, set a
//! shelf or tagged the work told nobody but Bookclerk, so none of that is
//! read here; the stars of a review's own writer go with it.

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, QueryOrder};

use super::library_model::{find_chunked_by, find_chunked_paged};
use super::personal_merge::Review;
use super::{parse_dt, LibraryStore};
use crate::entities::{portal_identities, user_reviews, user_title_state};
use crate::error::Result;
use crate::models::{QueueWisher, UserStatus};

/// One patron's written review of a work, with the stars they gave it.
#[derive(Debug, Clone, PartialEq)]
pub struct PatronReview {
    /// Who wrote it: the name and picture other patrons already see on a
    /// wish.
    pub author: QueueWisher,
    /// The headline and text.
    pub review: Review,
    /// Their overall rating, 0.5 to 5.
    pub rating_overall: Option<f64>,
    /// Their narration rating, 0.5 to 5.
    pub rating_performance: Option<f64>,
    /// Their story rating, 0.5 to 5.
    pub rating_story: Option<f64>,
    /// When the text last changed.
    pub written_at: DateTime<Utc>,
}

impl LibraryStore {
    /// Every active patron's written review of `work_id`, the newest first.
    ///
    /// Reads no scope: the caller checks that whoever asks may see the work.
    ///
    /// # Arguments
    ///
    /// * `work_id` - The work (`works.id`).
    /// * `except` - A patron (`users.id`) whose review is left out: the one
    ///   asking, who sees their own elsewhere.
    ///
    /// # Returns
    ///
    /// The reviews, empty for an unknown work. A disabled user's review is
    /// left out.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn patron_reviews(
        &self,
        work_id: &str,
        except: Option<i64>,
    ) -> Result<Vec<PatronReview>> {
        let rows = find_chunked_paged::<user_reviews::Entity, _>(
            self,
            &[work_id.to_owned()],
            &[user_reviews::Column::UserId],
            |part| {
                user_reviews::Entity::find()
                    .filter(user_reviews::Column::WorkId.is_in(part.iter().cloned()))
            },
        )
        .await?;
        let writers: Vec<i64> = rows
            .iter()
            .map(|r| r.user_id)
            .filter(|id| Some(*id) != except)
            .collect();
        if writers.is_empty() {
            return Ok(Vec::new());
        }
        let users = self.users_by_ids(&writers).await?;
        let states: HashMap<i64, user_title_state::Model> =
            find_chunked_by(self, &writers, 1, |part| {
                user_title_state::Entity::find()
                    .filter(user_title_state::Column::WorkId.eq(work_id))
                    .filter(user_title_state::Column::UserId.is_in(part.iter().copied()))
            })
            .await?
            .into_iter()
            .map(|s| (s.user_id, s))
            .collect();
        // The picture of the first identity that has one, by id.
        let mut pictures: HashMap<i64, (i64, String)> = HashMap::new();
        for identity in find_chunked_by(self, &writers, 1, |part| {
            portal_identities::Entity::find()
                .filter(portal_identities::Column::UserId.is_in(part.iter().copied()))
                .order_by_asc(portal_identities::Column::Id)
        })
        .await?
        {
            let picture = identity.picture_url.filter(|p| !p.trim().is_empty());
            if let (Some(user), Some(picture)) = (identity.user_id, picture) {
                pictures.entry(user).or_insert((identity.id, picture));
            }
        }
        let mut out: Vec<PatronReview> = rows
            .into_iter()
            .filter_map(|row| {
                if Some(row.user_id) == except {
                    return None;
                }
                let user = users
                    .get(&row.user_id)
                    .filter(|u| u.status == UserStatus::Active)?;
                let state = states.get(&row.user_id);
                let picture = pictures.remove(&row.user_id);
                Some(PatronReview {
                    author: QueueWisher {
                        user_id: Some(user.id),
                        identity_id: picture.as_ref().map(|(id, _)| *id),
                        display_name: user
                            .display_name
                            .clone()
                            .filter(|name| !name.trim().is_empty()),
                        login_name: user.login_name.clone(),
                        avatar_source: user.avatar_source.clone(),
                        gravatar_hash: user
                            .email
                            .as_deref()
                            .map(str::trim)
                            .filter(|email| !email.is_empty())
                            .map(crate::gravatar_hash),
                        picture_url: picture.map(|(_, url)| url.trim().to_string()),
                        ..QueueWisher::default()
                    },
                    review: Review {
                        title: row.title,
                        text: row.body,
                    },
                    rating_overall: state.and_then(|s| s.rating_overall),
                    rating_performance: state.and_then(|s| s.rating_performance),
                    rating_story: state.and_then(|s| s.rating_story),
                    written_at: parse_dt(row.changed_at.as_deref().unwrap_or(&row.updated_at)),
                })
            })
            .collect();
        out.sort_by(|a, b| {
            b.written_at
                .cmp(&a.written_at)
                .then_with(|| a.author.user_id.cmp(&b.author.user_id))
        });
        Ok(out)
    }
}
