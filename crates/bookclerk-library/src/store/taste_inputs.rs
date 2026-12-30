//! Revisions of what a Discover taste is built from.
//!
//! A taste is built from a person's choices and from the library's
//! evidence, and both can change while it is built. Each kind of input has
//! a counter in `discover_input_revisions` that a write to it moves
//! forward by one ([`TasteInputKey`]). A builder reads the counters before
//! it reads its inputs ([`LibraryStore::taste_input_fence`]); the store
//! activates its generation only while the counters of the person's
//! decisions still stand, in the statement that moves the pointer
//! ([`LibraryStore::publish_discover_taste`]), and records the fence on
//! the generation. A reader compares the recorded fence with the counters
//! as they are to tell a taste built before a change, with no clock.
//!
//! Two kinds of counter:
//!
//! - **Decisions**, checked in the activating statement: the subject's own
//!   taste choices, what patrons may see ([`TasteInputKey::Scope`]) and the
//!   evidence people give ([`TasteInputKey::Evidence`]).
//! - **Catalog**, recorded and compared by readers only: what the taste
//!   reads of the held works ([`TasteInputKey::Held`], which moves only
//!   when a held work's stored title was added, removed or changed; see
//!   `store::taste_rows`) and the catalog's other machine writes
//!   ([`TasteInputKey::Catalog`]: work vectors, metadata fills). A scan or
//!   an embedding run moves these many times a second, and a build that
//!   had to outrun them would never publish; the input digest is compared
//!   again when they moved, and a reader sees a later move as a stale
//!   taste. While the taste rows have no finished build, the `library`
//!   live topic (holdings, editions and scans) stands in for the held
//!   counter.
//!
//! A write made as one atomic batch carries its bump in the batch
//! ([`taste_input_bump`]). A write that is a single statement on the store
//! connection bumps right after it commits
//! (`LibraryStore::bump_taste_inputs`): a builder between the two can
//! publish a taste from before the write, and the bump then marks it
//! stale for the next reader.

use bookclerk_plugin_abi::{DbValue, TypedDbStatement};
use sea_orm::EntityTrait;

use super::discover::DiscoverSubject;
use super::LibraryStore;
use crate::entities::discover_input_revisions;
use crate::error::{LibraryError, Result};
use crate::store_support::batch;
use crate::store_support::LiveTopic;

/// One counter of what tastes are built from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[doc(hidden)]
pub enum TasteInputKey<'a> {
    /// One subject's taste choices (works left out, the library setting,
    /// what an axis is called and how much it counts) and the language
    /// they chose for Discover, by subject key.
    Subject(&'a str),
    /// What patrons may see: a visibility rule or a membership changed.
    Scope,
    /// Evidence people give: ratings, finishes, tags, wishes, listening
    /// and store account links; and whether the library counts visits.
    Evidence,
    /// Machine writes to the catalog that no live topic counts: a work
    /// vector stored or made again, an edition's metadata filled in.
    Catalog,
    /// What a taste reads of the held works: a held work's stored title
    /// (`taste_work_rows`) was added, removed or changed.
    Held,
    /// The vectors of what is said in books: one was stored or made again.
    /// No taste is built from them, so no fence holds this one; the search
    /// by meaning goes by it to read them again
    /// ([`LibraryStore::transcript_vector_coverage`]).
    Transcripts,
}

impl TasteInputKey<'_> {
    /// The counter's key in `discover_input_revisions`. A library-wide
    /// key starts with `*`, which no subject key does.
    pub(super) fn as_str(&self) -> &str {
        match self {
            Self::Subject(key) => key,
            Self::Scope => "*scope",
            Self::Evidence => "*evidence",
            Self::Catalog => "*catalog",
            Self::Held => "*held",
            Self::Transcripts => "*transcripts",
        }
    }
}

/// The input revisions a taste was built or activated at.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize,
)]
pub struct TasteInputFence {
    /// The subject's own taste choices.
    pub subject: i64,
    /// What patrons may see.
    pub scope: i64,
    /// Evidence people give.
    pub evidence: i64,
    /// What the taste reads of the held works. Zero or more: the `*held`
    /// counter (`TasteInputKey::Held`), read while the taste rows have a
    /// finished build. Below zero: the `library` live topic (holdings,
    /// editions and scans) as `-(revision + 1)`, read while they have
    /// none and the titles come from the library's model, so the two
    /// sources never read alike.
    pub library: i64,
    /// Work vectors and metadata fills.
    pub catalog: i64,
}

impl TasteInputFence {
    /// The fence as stored on a generation: its five counters joined by
    /// dots.
    #[must_use]
    pub fn encode(&self) -> String {
        format!(
            "{}.{}.{}.{}.{}",
            self.subject, self.scope, self.evidence, self.library, self.catalog
        )
    }

    /// The fence [`Self::encode`] wrote, or `None` for any other text
    /// (a generation written before fences is empty there).
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let mut parts = text.split('.').map(str::parse::<i64>);
        let mut next = || parts.next().and_then(std::result::Result::ok);
        let fence = Self {
            subject: next()?,
            scope: next()?,
            evidence: next()?,
            library: next()?,
            catalog: next()?,
        };
        parts.next().is_none().then_some(fence)
    }

    /// Whether the fence was read while the taste rows had a finished
    /// build ([`super::taste_rows::TASTE_ROWS_LAYOUT`]), so the held
    /// works' titles are read from them.
    #[must_use]
    pub fn held_rows_built(&self) -> bool {
        self.library >= 0
    }

    /// Whether the counters of people's decisions (choices, scope and
    /// evidence) are the same in both; the catalog counters may differ.
    #[must_use]
    pub fn same_decisions(&self, other: &Self) -> bool {
        self.subject == other.subject
            && self.scope == other.scope
            && self.evidence == other.evidence
    }
}

/// The statements that move `key`'s counter forward by one, for the
/// atomic batch of the write it covers: the row is created at 0 when it
/// is missing, then counted up, so two first writes at once count twice.
///
/// Place them after the batch's data writes, so the counter row is locked
/// last.
#[must_use]
#[doc(hidden)]
pub fn taste_input_bump(key: TasteInputKey<'_>) -> [TypedDbStatement; 2] {
    [
        batch::exec(
            "INSERT OR IGNORE INTO discover_input_revisions (fence_key, revision) VALUES (?, 0)",
            vec![batch::text(key.as_str())],
        ),
        batch::exec(
            "UPDATE discover_input_revisions SET revision = revision + 1 WHERE fence_key = ?",
            vec![batch::text(key.as_str())],
        ),
    ]
}

/// [`taste_input_bump`] for a write that only sometimes changes what a
/// taste is built from: the counter moves only while `condition` holds
/// when the batch reaches these statements.
///
/// # Arguments
///
/// * `key` - The counter.
/// * `condition` - A SQL condition over what the batch wrote before.
/// * `binds` - The condition's binds, in order.
#[must_use]
#[doc(hidden)]
pub fn taste_input_bump_when(
    key: TasteInputKey<'_>,
    condition: &str,
    binds: Vec<DbValue>,
) -> [TypedDbStatement; 2] {
    let mut update = vec![batch::text(key.as_str())];
    update.extend(binds);
    [
        batch::exec(
            "INSERT OR IGNORE INTO discover_input_revisions (fence_key, revision) VALUES (?, 0)",
            vec![batch::text(key.as_str())],
        ),
        batch::exec(
            &format!(
                "UPDATE discover_input_revisions SET revision = revision + 1 \
                 WHERE fence_key = ? AND {condition}"
            ),
            update,
        ),
    ]
}

/// The condition, for a statement of an activation, that the decision
/// counters of `subject_key` still read as `fence` has them, with its
/// binds. A counter with no row reads 0.
pub(crate) fn decisions_stand(
    subject_key: &str,
    fence: &TasteInputFence,
) -> (&'static str, Vec<DbValue>) {
    (
        "NOT EXISTS (SELECT 1 FROM discover_input_revisions \
         WHERE (fence_key = ? AND revision <> ?) OR (fence_key = ? AND revision <> ?) \
         OR (fence_key = ? AND revision <> ?))",
        vec![
            batch::text(subject_key),
            batch::int(fence.subject),
            batch::text(TasteInputKey::Scope.as_str()),
            batch::int(fence.scope),
            batch::text(TasteInputKey::Evidence.as_str()),
            batch::int(fence.evidence),
        ],
    )
}

impl LibraryStore {
    /// The input revisions of `subject`'s taste as they are now.
    ///
    /// A builder reads this before it reads its inputs, so whatever it
    /// then reads is at least as new as the fence.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn taste_input_fence(&self, subject: &DiscoverSubject) -> Result<TasteInputFence> {
        self.taste_input_fence_of(&subject.key()).await
    }

    /// [`Self::taste_input_fence`] by subject key.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    #[doc(hidden)]
    pub async fn taste_input_fence_of(&self, key: &str) -> Result<TasteInputFence> {
        // One batch of one-row reads, so it fits an adapter that returns
        // a single row per statement.
        let counter = |key: &str| {
            batch::query(
                "SELECT revision FROM discover_input_revisions WHERE fence_key = ?",
                vec![batch::text(key)],
                1,
            )
        };
        let reads = vec![
            counter(key),
            counter(TasteInputKey::Scope.as_str()),
            counter(TasteInputKey::Evidence.as_str()),
            batch::query(
                "SELECT revision FROM live_topic_revisions WHERE topic = ?",
                vec![batch::text(LiveTopic::Library.as_str())],
                1,
            ),
            counter(TasteInputKey::Catalog.as_str()),
            counter(TasteInputKey::Held.as_str()),
            counter(super::taste_rows::TASTE_ROWS_LAYOUT_KEY),
        ];
        let reply = self
            .execute_host_batch(batch::request(
                &format!("taste-inputs-read-{}", uuid::Uuid::new_v4()),
                reads,
            ))
            .await?;
        // A counter with no row has counted nothing.
        let at = |index: usize| {
            let value = reply
                .statements
                .get(index)
                .and_then(|statement| statement.rows.first())
                .and_then(|row| row.values.first());
            match value {
                Some(DbValue::Int64(revision)) => *revision,
                None
                | Some(
                    DbValue::Null(_)
                    | DbValue::Boolean(_)
                    | DbValue::Float64(_)
                    | DbValue::Text(_)
                    | DbValue::Bytes(_),
                ) => 0,
            }
        };
        // The rows count only once a build of this layout finished; until
        // then the titles are read from the model, which the `library`
        // topic covers.
        let library = if at(6) == super::taste_rows::TASTE_ROWS_LAYOUT {
            at(5)
        } else {
            at(3).saturating_add(1).saturating_neg()
        };
        Ok(TasteInputFence {
            subject: at(0),
            scope: at(1),
            evidence: at(2),
            library,
            catalog: at(4),
        })
    }

    /// `key`'s counter as it is now; 0 when it has counted nothing.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub(super) async fn taste_input_revision(&self, key: TasteInputKey<'_>) -> Result<i64> {
        let row = discover_input_revisions::Entity::find_by_id(key.as_str())
            .one(self.db())
            .await
            .map_err(LibraryError::Orm)?;
        Ok(row.map_or(0, |row| row.revision))
    }

    /// Moves `key`'s counter forward by one in a batch of its own, for a
    /// write that is a single statement on the store connection and has
    /// just committed.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    #[doc(hidden)]
    pub async fn bump_taste_inputs(&self, key: TasteInputKey<'_>) -> Result<()> {
        let operation_id = format!("taste-inputs-{}", uuid::Uuid::new_v4());
        self.execute_host_batch(batch::request(
            &operation_id,
            taste_input_bump(key).to_vec(),
        ))
        .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{sqlite, Profile};

    #[test]
    fn a_fence_round_trips_and_other_text_is_no_fence() {
        let fence = TasteInputFence {
            subject: 3,
            scope: 0,
            evidence: 41,
            library: 9000,
            catalog: 7,
        };
        assert_eq!(TasteInputFence::parse(&fence.encode()), Some(fence));
        for text in ["", "1.2.3.4", "1.2.3.4.5.6", "a.b.c.d.e", "1.2.3.4.x"] {
            assert_eq!(TasteInputFence::parse(text), None, "{text:?}");
        }
        let catalog_moved = TasteInputFence {
            library: 9001,
            catalog: 8,
            ..fence
        };
        assert!(fence.same_decisions(&catalog_moved));
        for moved in [
            TasteInputFence {
                subject: 4,
                ..fence
            },
            TasteInputFence { scope: 1, ..fence },
            TasteInputFence {
                evidence: 42,
                ..fence
            },
        ] {
            assert!(!fence.same_decisions(&moved));
        }
    }

    /// Each key counts on its own, a subject's first bump creates its
    /// row, and no bump moves another subject's counter.
    #[tokio::test]
    async fn each_key_counts_its_own_writes_under_every_profile() {
        for profile in Profile::ALL {
            let name = profile.name();
            let store = sqlite::memory(profile).await.into_store();
            let alice = DiscoverSubject::User(1);
            let bob = DiscoverSubject::User(2);
            let start = store.taste_input_fence(&alice).await.unwrap();
            assert_eq!(
                (start.subject, start.scope, start.evidence, start.catalog),
                (0, 0, 0, 0),
                "{name}"
            );
            let alice_key = alice.key();
            for key in [
                TasteInputKey::Subject(&alice_key),
                TasteInputKey::Subject(&alice_key),
                TasteInputKey::Scope,
                TasteInputKey::Evidence,
                TasteInputKey::Evidence,
                TasteInputKey::Evidence,
                TasteInputKey::Catalog,
            ] {
                store.bump_taste_inputs(key).await.unwrap();
            }
            let hers = store.taste_input_fence(&alice).await.unwrap();
            assert_eq!(
                (hers.subject, hers.scope, hers.evidence, hers.catalog),
                (2, 1, 3, 1),
                "{name}"
            );
            assert_eq!(hers.library, start.library, "{name}");
            let his = store.taste_input_fence(&bob).await.unwrap();
            assert_eq!(
                (his.subject, his.scope, his.evidence, his.catalog),
                (0, 1, 3, 1),
                "{name}"
            );
        }
    }

    /// The evidence and scope counters as they stand.
    async fn decisions(store: &LibraryStore) -> (i64, i64) {
        let fence = store
            .taste_input_fence(&DiscoverSubject::Operator)
            .await
            .unwrap();
        (fence.evidence, fence.scope)
    }

    /// A role decides whether a scope applies, so a role change is a
    /// visibility change: tastes and feeds from before it read as stale.
    #[tokio::test]
    async fn a_role_change_moves_the_scope_revision_under_every_profile() {
        for profile in Profile::ALL {
            let name = profile.name();
            let store = sqlite::memory(profile).await.into_store();
            store
                .create_user(crate::UserRole::Owner, Some("Olive"), None)
                .await
                .unwrap();
            let admin = store
                .create_user(crate::UserRole::Administrator, Some("Ada"), None)
                .await
                .unwrap();
            let (_, before) = decisions(&store).await;
            let demoted = store
                .set_user_role(admin.id, crate::UserRole::Member)
                .await
                .unwrap();
            assert_eq!(demoted.role, crate::UserRole::Member, "{name}");
            let (_, after) = decisions(&store).await;
            assert_eq!(after, before + 1, "{name}");
        }
    }

    /// What a store says a wished book is about is part of what a taste
    /// is built from; a price is not.
    #[tokio::test]
    async fn a_wishs_store_text_moves_the_evidence_revision_under_every_profile() {
        for profile in Profile::ALL {
            let name = profile.name();
            let store = sqlite::memory(profile).await.into_store();
            let wish = store
                .create_title_request(&crate::NewTitleRequest {
                    uuid: None,
                    identity_id: None,
                    title: "Overlord".into(),
                    authors: None,
                    asin: Some("B0WISH0001".into()),
                    isbn: None,
                    notes: None,
                    status: crate::RequestStatus::Open,
                    resolved_edition_id: None,
                    cover_url: None,
                })
                .await
                .unwrap();
            let source =
                |description: Option<&str>, price: Option<i64>| crate::NewTitleRequestSource {
                    source: "audible".into(),
                    product_id: "B0WISH0001".into(),
                    description: description.map(str::to_string),
                    price_cents: price,
                    ..Default::default()
                };
            let (start, _) = decisions(&store).await;
            // A snapshot with nothing a text is made from.
            store
                .upsert_title_request_sources(wish.id, &[source(None, Some(999))])
                .await
                .unwrap();
            assert_eq!(decisions(&store).await.0, start, "{name}: a price only");
            store
                .upsert_title_request_sources(
                    wish.id,
                    &[source(Some("The Normandy landings."), Some(999))],
                )
                .await
                .unwrap();
            assert_eq!(decisions(&store).await.0, start + 1, "{name}: a synopsis");
            // The same synopsis again, at another price.
            store
                .upsert_title_request_sources(
                    wish.id,
                    &[source(Some("The Normandy landings."), Some(799))],
                )
                .await
                .unwrap();
            assert_eq!(decisions(&store).await.0, start + 1, "{name}: unchanged");
        }
    }
}
