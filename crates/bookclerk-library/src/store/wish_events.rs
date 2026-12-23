//! The wishlist events: `wishlist_added`, `wishlist_updated` and
//! `wishlist_removed` (`docs/plugins/abi.md`, *Wishlist and follow events*).

use super::personal_events::ChangeOrigin;
use super::{taste_inputs, LibraryStore};
use crate::models::{PublishDomainEventSpec, RequestStatus, TitleRequestRecord};

/// What a write did to one wish.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum WishChange {
    /// A patron wished for a book, or reopened a wish they had cancelled.
    Added,
    /// An open wish names another edition, or its store lookups finished.
    Updated,
    /// An open wish now stands for another work: its store lookups placed it
    /// there, or a wish for another work folded into it.
    Moved {
        /// The work the moved or folded wish named before (`works.id`).
        from: String,
    },
    /// A wish was cancelled, folded into another of the patron's, or
    /// deleted with its patron.
    Removed,
}

impl WishChange {
    /// The event type published for the change.
    fn event_type(&self) -> &'static str {
        match self {
            Self::Added => crate::WISHLIST_ADDED,
            Self::Updated | Self::Moved { .. } => crate::WISHLIST_UPDATED,
            Self::Removed => crate::WISHLIST_REMOVED,
        }
    }

    /// What moving a wish from `before` to `after` did; `None` when it was
    /// and stays cancelled.
    pub(crate) fn between(before: RequestStatus, after: RequestStatus) -> Option<Self> {
        match (before, after) {
            (RequestStatus::Open, RequestStatus::Open) => Some(Self::Updated),
            (RequestStatus::Open, RequestStatus::Cancelled) => Some(Self::Removed),
            (RequestStatus::Cancelled, RequestStatus::Open) => Some(Self::Added),
            (RequestStatus::Cancelled, RequestStatus::Cancelled) => None,
        }
    }
}

impl LibraryStore {
    /// Records what a committed write did to a wish: it crosses the
    /// patron's links, their taste reads as stale, and the event for
    /// `change` is published.
    ///
    /// Best effort: the row is already committed, so a failure is logged
    /// rather than undoing it. Discover's daily refresh still picks the
    /// change up.
    ///
    /// # Arguments
    ///
    /// * `uuid` - The wish's uuid.
    /// * `identity_id` - The portal identity that wished for it, when any.
    /// * `change` - What the write did; `None` publishes no event.
    /// * `origin` - Who made the change.
    pub(crate) async fn after_wish_change(
        &self,
        uuid: &str,
        identity_id: Option<i64>,
        change: Option<WishChange>,
        origin: ChangeOrigin<'_>,
    ) {
        let wish = match self.get_title_request_by_uuid(uuid).await {
            Ok(wish) => wish,
            Err(err) => {
                tracing::warn!(request = %uuid, error = %err, "could not read a wish to announce it");
                None
            }
        };
        self.after_wish_change_of(uuid, identity_id, change, wish.as_ref(), origin)
            .await;
    }

    /// [`Self::after_wish_change`] for a wish already read, which is the
    /// only way to name the book of one that was deleted.
    pub(super) async fn after_wish_change_of(
        &self,
        uuid: &str,
        identity_id: Option<i64>,
        change: Option<WishChange>,
        wish: Option<&TitleRequestRecord>,
        origin: ChangeOrigin<'_>,
    ) {
        // The person's wish crosses their links.
        self.note_wish_change(uuid).await;
        // A wish is evidence of taste: a taste built before this one
        // reads as stale. Best effort like the event, for the same reason.
        if let Err(err) = self
            .bump_taste_inputs(taste_inputs::TasteInputKey::Evidence)
            .await
        {
            tracing::warn!(request = %uuid, error = %err, "could not mark tastes stale after a wish");
        }
        let Some(change) = change else {
            return;
        };
        let event_type = change.event_type();
        let previous_work_id = match change {
            WishChange::Moved { from } => Some(from),
            WishChange::Added | WishChange::Updated | WishChange::Removed => None,
        };
        let user_id = match identity_id {
            Some(id) => match self.get_portal_identity_by_id(id).await {
                Ok(identity) => identity.and_then(|identity| identity.user_id),
                Err(err) => {
                    tracing::warn!(request = %uuid, error = %err, "could not read whose wish to announce");
                    None
                }
            },
            None => None,
        };
        let payload = serde_json::json!({
            "requestId": uuid,
            "identityId": identity_id,
            "userId": user_id,
            "origin": origin.as_str(),
            "originPlugin": origin.plugin_key(),
            "workId": wish.map(|w| &w.work_id),
            "previousWorkId": previous_work_id,
            "editionId": wish.and_then(|w| w.edition_id.as_ref()),
            "title": wish.map(|w| &w.title),
            "authors": wish.and_then(|w| w.authors.as_ref()),
            "asin": wish.and_then(|w| w.asin.as_ref()),
            "isbn": wish.and_then(|w| w.isbn.as_ref()),
        });
        let spec = PublishDomainEventSpec {
            event_type: event_type.into(),
            schema_version: 1,
            correlation_id: uuid.to_string(),
            // Each write is its own change; a reopened wish is a new event.
            dedup_key: format!("{event_type}:{uuid}:{}", uuid::Uuid::new_v4()),
            payload: payload.to_string(),
            ordering_key: uuid.to_string(),
            ..PublishDomainEventSpec::default()
        };
        if let Err(err) = self.publish_domain_event(spec).await {
            tracing::warn!(request = %uuid, event = event_type, error = %err, "could not publish a wishlist event");
        }
    }
}
