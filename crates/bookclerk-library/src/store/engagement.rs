//! The record of what recommendations led to: which consenting patron was
//! shown a page by which campaign run, whether they visited it, and what
//! they did with the book next.
//!
//! Nothing is recorded about a patron who has not turned it on
//! ([`EngagementConsent`]) or while the administrators have it off
//! ([`EngagementSettings`]): each insert is conditioned on both in the
//! statement itself, so a choice made meanwhile on another node counts.
//! Turning it off deletes the patron's rows in the same batch.
//!
//! Each step happens once per exposure whichever node handles it. The write
//! that takes the step stamps the row with its own batch id, and the totals
//! of the run move in the same batch only where that stamp is. Totals name
//! nobody, so they outlive the rows.

use std::collections::BTreeSet;

use bookclerk_plugin_abi::{DbValue, TypedDbStatement};
use chrono::{DateTime, Duration, Utc};
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, QueryOrder, QuerySelect};

use super::taste_inputs::{taste_input_bump, taste_input_bump_when, TasteInputKey};
use super::discover::DiscoverSubject;
use super::LibraryStore;
use crate::engagement::{
    weekly_run, Attribution, Conversion, ConversionKind, EngagementConsent, EngagementSettings,
    OpenedImage, RunTotals, Surface, VisitOutcome, CONVERSION_WINDOW_DAYS, DISCOVER_CAMPAIGN,
    ENGAGEMENT_RETENTION_DAYS, ENGAGEMENT_TOTALS_RETENTION_DAYS, MAX_DISCOVER_VISITS,
    MAX_TASTE_VISITS, VISIT_WINDOW_DAYS,
};
use crate::entities::{
    engagement_consents, engagement_conversions, engagement_exposure_works, engagement_exposures,
    engagement_settings, engagement_totals,
};
use crate::error::{LibraryError, Result};
use crate::models::PublishDomainEventSpec;
use crate::store_support::batch;
use crate::token_hash::hash_token;

/// Most works recorded for one exposure. A page about more new titles than
/// this counts what happens to the first ones.
pub const MAX_EXPOSED_WORKS: usize = 40;

/// Condition of a write about the patron bound to its one parameter: they
/// record visits, and so does the library.
const RECORDS_VISITS: &str = "EXISTS (SELECT 1 FROM engagement_consents WHERE user_id = ? \
     AND visits = 1) AND NOT EXISTS (SELECT 1 FROM engagement_settings WHERE visits = 0)";

/// Condition of a write about the patron bound to its one parameter: they
/// let opens be estimated, and so does the library, which has to have said
/// so.
const ESTIMATES_OPENS: &str = "EXISTS (SELECT 1 FROM engagement_consents WHERE user_id = ? \
     AND opens = 1) AND EXISTS (SELECT 1 FROM engagement_settings WHERE opens = 1)";

/// The exposure a patron, campaign, run and placement name, whose four
/// parameters [`exposure_key`] gives.
const EXPOSURE_KEY: &str = "user_id = ? AND campaign = ? AND run = ? AND placement = ?";

/// The parameters of [`EXPOSURE_KEY`].
fn exposure_key(user_id: i64, at: &Attribution) -> Vec<DbValue> {
    vec![
        batch::int(user_id),
        batch::text(at.campaign()),
        batch::text(at.run()),
        batch::text(at.placement()),
    ]
}

/// A stored RFC 3339 time.
///
/// # Errors
///
/// [`LibraryError::Invalid`] when it does not parse.
fn stored_time(s: &str) -> Result<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(s)
        .map(|t| t.with_timezone(&Utc))
        .map_err(|err| LibraryError::Invalid(format!("stored engagement time `{s}`: {err}")))
}

/// The attribution of a stored exposure.
///
/// # Errors
///
/// [`LibraryError::Invalid`] when a part breaks the rules it was stored
/// under.
fn stored_attribution(row: &engagement_exposures::Model) -> Result<Attribution> {
    Attribution::new(&row.campaign, &row.run, &row.placement).ok_or_else(|| {
        LibraryError::Invalid(format!("stored exposure {} is malformed", row.id))
    })
}

/// The statements that record that `at` will show `user_id` the page
/// `landing`, about `works`. They do nothing for a patron who does not
/// record visits. A place shown again in the same run keeps its row and
/// adds the works, until it is visited: what they saw then stays.
///
/// # Arguments
///
/// * `works` - The works the page is shown for; the first
///   [`MAX_EXPOSED_WORKS`] are kept.
/// * `now` - The time the visit window starts.
/// * `most` - How many exposures the patron may have in the run; `None` for
///   any number.
///
/// # Returns
///
/// The statements in order. The first is [`lock_consent`], so requests at
/// once are counted one after another, and a patron who turns visits off
/// meanwhile leaves no row behind.
pub(super) fn exposure_statements(
    user_id: i64,
    surface: Surface,
    at: &Attribution,
    landing: &str,
    works: &[String],
    now: DateTime<Utc>,
    most: Option<i64>,
) -> Vec<TypedDbStatement> {
    let mut row = vec![
        batch::text(&uuid::Uuid::new_v4().to_string()),
        batch::int(user_id),
        batch::text(surface.as_str()),
        batch::text(at.campaign()),
        batch::text(at.run()),
        batch::text(at.placement()),
        batch::text(landing),
        batch::text(&now.to_rfc3339()),
        batch::int(user_id),
    ];
    let room = most.map_or("", |most| {
        row.extend([
            batch::int(user_id),
            batch::text(at.campaign()),
            batch::text(at.run()),
            batch::int(most),
        ]);
        " AND (SELECT COUNT(*) FROM engagement_exposures \
         WHERE user_id = ? AND campaign = ? AND run = ?) < ?"
    });
    let mut statements = vec![lock_consent(user_id)];
    statements.push(batch::exec(
        &format!(
            "INSERT OR IGNORE INTO engagement_exposures \
             (id, user_id, surface, campaign, run, placement, landing, created_at) \
             SELECT ?, ?, ?, ?, ?, ?, ?, ? WHERE {RECORDS_VISITS}{room}"
        ),
        row,
    ));
    let distinct: BTreeSet<&String> = works.iter().take(MAX_EXPOSED_WORKS).collect();
    statements.extend(distinct.into_iter().map(|work| {
        let mut parameters = vec![batch::text(work)];
        parameters.extend(exposure_key(user_id, at));
        batch::exec(
            &format!(
                "INSERT OR IGNORE INTO engagement_exposure_works (exposure_id, work_id) \
                 SELECT id, ? FROM engagement_exposures \
                 WHERE {EXPOSURE_KEY} AND visited_at IS NULL"
            ),
            parameters,
        )
    }));
    statements
}

/// Locks the patron's consent row for the rest of the batch.
///
/// Every batch that adds records about a patron starts with it, and saving
/// their consent writes the same row first. So a batch either finishes
/// before they turn recording off, which then deletes what it added, or
/// reads the new choice; and two that count the same patron's exposures run
/// one after the other. Without it neither holds where a statement sees only
/// what was committed before it (PostgreSQL at `READ COMMITTED`).
fn lock_consent(user_id: i64) -> TypedDbStatement {
    batch::exec(
        "UPDATE engagement_consents SET visits = visits WHERE user_id = ?",
        vec![batch::int(user_id)],
    )
}

/// The row [`count`] adds to, made when the run has none yet.
fn totals_row(at: &Attribution, surface: Surface, now: &str) -> TypedDbStatement {
    batch::exec(
        "INSERT OR IGNORE INTO engagement_totals (campaign, run, surface, first_at) \
         VALUES (?, ?, ?, ?)",
        vec![
            batch::text(at.campaign()),
            batch::text(at.run()),
            batch::text(surface.as_str()),
            batch::text(now),
        ],
    )
}

/// Adds one to `column` of a run's totals when `condition` holds.
///
/// # Arguments
///
/// * `column` - A counter column, never from outside.
/// * `condition` - SQL over `parameters`.
fn count(
    at: &Attribution,
    surface: Surface,
    column: &str,
    condition: &str,
    parameters: Vec<DbValue>,
) -> TypedDbStatement {
    let mut all = vec![
        batch::text(at.campaign()),
        batch::text(at.run()),
        batch::text(surface.as_str()),
    ];
    all.extend(parameters);
    batch::exec(
        &format!(
            "UPDATE engagement_totals SET {column} = {column} + 1 \
             WHERE campaign = ? AND run = ? AND surface = ? AND {condition}"
        ),
        all,
    )
}

/// The statements that mark an exposure as shown, once, and count it. The
/// batch they join starts with [`lock_consent`].
fn shown_statements(
    user_id: i64,
    surface: Surface,
    at: &Attribution,
    batch_id: &str,
    now: &str,
) -> Vec<TypedDbStatement> {
    let mut mark = vec![batch::text(now), batch::text(batch_id)];
    mark.extend(exposure_key(user_id, at));
    mark.push(batch::int(user_id));
    let this = || {
        let mut parameters = exposure_key(user_id, at);
        parameters.push(batch::text(batch_id));
        parameters
    };
    let mut first_in_run = this();
    first_in_run.extend([
        batch::int(user_id),
        batch::text(at.campaign()),
        batch::text(at.run()),
        batch::text(batch_id),
    ]);
    let marked = format!(
        "EXISTS (SELECT 1 FROM engagement_exposures WHERE {EXPOSURE_KEY} AND shown_batch = ?)"
    );
    vec![
        batch::exec(
            &format!(
                "UPDATE engagement_exposures SET shown_at = ?, shown_batch = ? \
                 WHERE {EXPOSURE_KEY} AND shown_at IS NULL AND {RECORDS_VISITS}"
            ),
            mark,
        ),
        totals_row(at, surface, now),
        count(at, surface, "exposures", &marked, this()),
        count(
            at,
            surface,
            "patrons",
            &format!(
                "{marked} AND NOT EXISTS (SELECT 1 FROM engagement_exposures WHERE user_id = ? \
                 AND campaign = ? AND run = ? AND shown_at IS NOT NULL AND shown_batch <> ?)"
            ),
            first_in_run,
        ),
    ]
}

/// The statements that record the first visit to an exposure and count it.
/// The first one's row count says whether this was it. The batch they join
/// starts with [`lock_consent`].
fn visit_statements(
    user_id: i64,
    surface: Surface,
    at: &Attribution,
    batch_id: &str,
    now: DateTime<Utc>,
) -> Vec<TypedDbStatement> {
    let stamp = now.to_rfc3339();
    let mut mark = vec![batch::text(&stamp), batch::text(batch_id)];
    mark.extend(exposure_key(user_id, at));
    mark.push(batch::text(
        &(now - Duration::days(VISIT_WINDOW_DAYS)).to_rfc3339(),
    ));
    mark.push(batch::int(user_id));
    let mut this = exposure_key(user_id, at);
    this.push(batch::text(batch_id));
    let mut statements = vec![batch::exec(
        &format!(
            "UPDATE engagement_exposures SET visited_at = ?, visit_batch = ? \
             WHERE {EXPOSURE_KEY} AND visited_at IS NULL AND created_at > ? AND {RECORDS_VISITS}"
        ),
        mark,
    )];
    statements.extend(shown_statements(user_id, surface, at, batch_id, &stamp));
    statements.push(count(
        at,
        surface,
        "visits",
        &format!(
            "EXISTS (SELECT 1 FROM engagement_exposures WHERE {EXPOSURE_KEY} AND visit_batch = ?)"
        ),
        this.clone(),
    ));
    // A visit that counts toward their taste makes the stored one old.
    this.push(batch::int(user_id));
    statements.extend(taste_input_bump_when(
        TasteInputKey::Subject(&DiscoverSubject::User(user_id).key()),
        &format!(
            "EXISTS (SELECT 1 FROM engagement_exposures WHERE {EXPOSURE_KEY} AND visit_batch = ?) \
             AND EXISTS (SELECT 1 FROM engagement_consents WHERE user_id = ? AND taste = 1)"
        ),
        this,
    ));
    statements
}

impl LibraryStore {
    /// What the administrators allow; the default when they never chose.
    ///
    /// # Errors
    ///
    /// Returns the read error.
    pub async fn engagement_settings(&self) -> Result<EngagementSettings> {
        Ok(engagement_settings::Entity::find_by_id(1)
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .map_or_else(EngagementSettings::default, |row| EngagementSettings {
                visits: row.visits != 0,
                opens: row.opens != 0,
            }))
    }

    /// Saves what the administrators allow.
    ///
    /// Turning visits off stops new records at once and keeps the ones
    /// there are until they are due for deletion. Changing that switch, on
    /// or off, makes every stored taste old, since it may count visits that
    /// no longer do or lack ones that do again.
    ///
    /// # Errors
    ///
    /// An error when the batch fails.
    pub async fn set_engagement_settings(&self, settings: EngagementSettings) -> Result<()> {
        let values = [
            batch::int(i64::from(settings.visits)),
            batch::int(i64::from(settings.opens)),
            batch::text(&super::now_str()),
        ];
        // Before the settings are written, while the old switch can be read.
        let mut statements = Vec::from(taste_input_bump_when(
            TasteInputKey::Evidence,
            "NOT EXISTS (SELECT 1 FROM engagement_settings WHERE id = 1 AND visits = ?)",
            vec![batch::int(i64::from(settings.visits))],
        ));
        statements.extend([
            batch::exec(
                "UPDATE engagement_settings SET visits = ?, opens = ?, updated_at = ? \
                 WHERE id = 1",
                values.to_vec(),
            ),
            batch::exec(
                "INSERT OR IGNORE INTO engagement_settings (id, visits, opens, updated_at) \
                 VALUES (1, ?, ?, ?)",
                values.to_vec(),
            ),
        ]);
        self.execute_host_batch(batch::request(
            &format!("engagement-settings-{}", uuid::Uuid::new_v4()),
            statements,
        ))
        .await?;
        Ok(())
    }

    /// What `user_id` allows; nothing when they never chose.
    ///
    /// # Errors
    ///
    /// Returns the read error.
    pub async fn engagement_consent(&self, user_id: i64) -> Result<EngagementConsent> {
        Ok(engagement_consents::Entity::find_by_id(user_id)
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .map_or_else(EngagementConsent::default, |row| {
                EngagementConsent {
                    visits: row.visits != 0,
                    taste: row.taste != 0,
                    opens: row.opens != 0,
                }
                .effective()
            }))
    }

    /// Saves what `user_id` allows. Turning visits or opens off deletes
    /// what was recorded about them for it in the same batch, and takes
    /// them out of the patrons its totals count; the rest of the totals,
    /// which name nobody, stay.
    ///
    /// # Arguments
    ///
    /// * `user_id` - The patron.
    /// * `consent` - The whole choice; `taste` is saved as off without
    ///   `visits`.
    ///
    /// # Errors
    ///
    /// An error when the batch fails (an unknown patron included).
    pub async fn set_engagement_consent(
        &self,
        user_id: i64,
        consent: EngagementConsent,
    ) -> Result<()> {
        let consent = consent.effective();
        let values = [
            batch::int(i64::from(consent.visits)),
            batch::int(i64::from(consent.taste)),
            batch::int(i64::from(consent.opens)),
            batch::text(&super::now_str()),
            batch::int(user_id),
        ];
        let mut statements = vec![
            batch::exec(
                "UPDATE engagement_consents SET visits = ?, taste = ?, opens = ?, \
                 updated_at = ? WHERE user_id = ?",
                values.to_vec(),
            ),
            batch::exec(
                "INSERT OR IGNORE INTO engagement_consents \
                 (visits, taste, opens, updated_at, user_id) VALUES (?, ?, ?, ?, ?)",
                values.to_vec(),
            ),
        ];
        if !consent.visits {
            statements.extend([
                // Shown again after turning it back on, they count anew.
                batch::exec(
                    "UPDATE engagement_totals SET patrons = patrons - 1 \
                     WHERE patrons > 0 AND EXISTS (SELECT 1 FROM engagement_exposures \
                     WHERE user_id = ? AND campaign = engagement_totals.campaign \
                     AND run = engagement_totals.run AND surface = engagement_totals.surface \
                     AND shown_at IS NOT NULL)",
                    vec![batch::int(user_id)],
                ),
                batch::exec(
                    "DELETE FROM engagement_conversions WHERE user_id = ?",
                    vec![batch::int(user_id)],
                ),
                batch::exec(
                    "DELETE FROM engagement_exposure_works WHERE exposure_id IN \
                     (SELECT id FROM engagement_exposures WHERE user_id = ?)",
                    vec![batch::int(user_id)],
                ),
                batch::exec(
                    "DELETE FROM engagement_exposures WHERE user_id = ?",
                    vec![batch::int(user_id)],
                ),
            ]);
        }
        if !consent.opens {
            statements.extend([
                batch::exec(
                    "UPDATE engagement_totals SET open_patrons = open_patrons - 1 \
                     WHERE open_patrons > 0 AND surface = ? AND EXISTS \
                     (SELECT 1 FROM engagement_open_patrons WHERE user_id = ? \
                     AND campaign = engagement_totals.campaign AND run = engagement_totals.run)",
                    vec![batch::text(Surface::Email.as_str()), batch::int(user_id)],
                ),
                batch::exec(
                    "DELETE FROM engagement_open_patrons WHERE user_id = ?",
                    vec![batch::int(user_id)],
                ),
            ]);
        }
        statements.extend(taste_input_bump(TasteInputKey::Subject(
            &DiscoverSubject::User(user_id).key(),
        )));
        self.execute_host_batch(batch::request(
            &format!("engagement-consent-{}", uuid::Uuid::new_v4()),
            statements,
        ))
        .await?;
        Ok(())
    }

    /// Whether a link to be sent to `user_id` should carry `at`: the
    /// exposure is recorded and the library still decorates links. Any
    /// other link goes out plain.
    ///
    /// # Errors
    ///
    /// Returns the read error.
    pub async fn engagement_exposed(&self, user_id: i64, at: &Attribution) -> Result<bool> {
        if !self.engagement_settings().await?.visits {
            return Ok(false);
        }
        Ok(self.exposure(user_id, at).await?.is_some())
    }

    /// The exposure row `at` names for `user_id`.
    ///
    /// # Errors
    ///
    /// Returns the read error.
    async fn exposure(
        &self,
        user_id: i64,
        at: &Attribution,
    ) -> Result<Option<engagement_exposures::Model>> {
        use engagement_exposures::Column;
        engagement_exposures::Entity::find()
            .filter(Column::UserId.eq(user_id))
            .filter(Column::Campaign.eq(at.campaign()))
            .filter(Column::Run.eq(at.run()))
            .filter(Column::Placement.eq(at.placement()))
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)
    }

    /// Records that a message carrying `at` was handed over for `user_id`.
    /// A message sent again, or to another address, counts once.
    ///
    /// # Errors
    ///
    /// An error when the batch fails.
    pub async fn record_engagement_shown(
        &self,
        user_id: i64,
        at: &Attribution,
        now: DateTime<Utc>,
    ) -> Result<()> {
        if self.exposure(user_id, at).await?.is_none() {
            return Ok(());
        }
        let batch_id = uuid::Uuid::new_v4().to_string();
        let mut statements = vec![lock_consent(user_id)];
        statements.extend(shown_statements(
            user_id,
            Surface::Email,
            at,
            &batch_id,
            &now.to_rfc3339(),
        ));
        self.execute_host_batch(batch::request(
            &format!("engagement-shown-{batch_id}"),
            statements,
        ))
        .await?;
        Ok(())
    }

    /// Records that `user_id`, signed in and using the page, visited
    /// `landing` from a message.
    ///
    /// `at` and `landing` come from the page's address, which anyone can
    /// write, so they only look up the exposure recorded for this patron
    /// when the message was made. Without one, or once it was visited or is
    /// older than [`VISIT_WINDOW_DAYS`], nothing is written.
    ///
    /// # Arguments
    ///
    /// * `user_id` - The signed-in patron.
    /// * `at` - What the link said about itself.
    /// * `landing` - The path of the page they are on.
    /// * `now` - The time of the visit.
    ///
    /// # Errors
    ///
    /// An error when a read or the batch fails.
    pub async fn record_engagement_visit(
        &self,
        user_id: i64,
        at: &Attribution,
        landing: &str,
        now: DateTime<Utc>,
    ) -> Result<VisitOutcome> {
        let Some(row) = self
            .exposure(user_id, at)
            .await?
            .filter(|row| row.surface == Surface::Email.as_str())
            .filter(|row| row.landing == landing && row.visited_at.is_none())
        else {
            return Ok(VisitOutcome::Ignored);
        };
        let batch_id = uuid::Uuid::new_v4().to_string();
        let mut statements = vec![lock_consent(user_id)];
        let visit_at = statements.len();
        statements.extend(visit_statements(
            user_id,
            Surface::Email,
            at,
            &batch_id,
            now,
        ));
        let reply = self
            .execute_host_batch(batch::request(
                &format!("engagement-visit-{batch_id}"),
                statements,
            ))
            .await?;
        if batch::rows_affected(&reply, visit_at) == 0 {
            return Ok(VisitOutcome::Ignored);
        }
        let works = self.exposed_works(&row.id).await?;
        self.publish_visit(user_id).await;
        Ok(VisitOutcome::Recorded { works })
    }

    /// Records that `user_id` opened `work_id` from one of Discover's
    /// shelves, once a week for each shelf and work and at most
    /// [`MAX_DISCOVER_VISITS`] times a week.
    ///
    /// # Arguments
    ///
    /// * `shelf` - The shelf's id. The caller has checked that the
    ///   patron's stored shelves show the work there.
    /// * `now` - The time of the visit.
    ///
    /// # Errors
    ///
    /// An error when a read or the batch fails.
    pub async fn record_discover_visit(
        &self,
        user_id: i64,
        shelf: &str,
        work_id: &str,
        now: DateTime<Utc>,
    ) -> Result<VisitOutcome> {
        let run = weekly_run(now);
        let Some(at) = Attribution::new(DISCOVER_CAMPAIGN, &run, &format!("{shelf}.{work_id}"))
        else {
            return Ok(VisitOutcome::Ignored);
        };
        // The batch checks these and the week's bound again; asking here
        // keeps it from starting a total for a run nothing is counted in.
        if !self.engagement_settings().await?.visits
            || !self.engagement_consent(user_id).await?.visits
        {
            return Ok(VisitOutcome::Ignored);
        }
        let seen = engagement_exposures::Entity::find()
            .select_only()
            .column(engagement_exposures::Column::Id)
            .filter(engagement_exposures::Column::UserId.eq(user_id))
            .filter(engagement_exposures::Column::Campaign.eq(DISCOVER_CAMPAIGN))
            .filter(engagement_exposures::Column::Run.eq(&run));
        let seen = sea_orm::PaginatorTrait::count(seen, &self.db)
            .await
            .map_err(LibraryError::Orm)?;
        if i64::try_from(seen).unwrap_or(i64::MAX) >= MAX_DISCOVER_VISITS {
            return Ok(VisitOutcome::Ignored);
        }
        let batch_id = uuid::Uuid::new_v4().to_string();
        let works = vec![work_id.to_owned()];
        let mut statements = exposure_statements(
            user_id,
            Surface::Discover,
            &at,
            &format!("/books/{work_id}"),
            &works,
            now,
            Some(MAX_DISCOVER_VISITS),
        );
        let visit_at = statements.len();
        statements.extend(visit_statements(
            user_id,
            Surface::Discover,
            &at,
            &batch_id,
            now,
        ));
        let reply = self
            .execute_host_batch(batch::request(
                &format!("engagement-discover-{batch_id}"),
                statements,
            ))
            .await?;
        if batch::rows_affected(&reply, visit_at) == 0 {
            return Ok(VisitOutcome::Ignored);
        }
        self.publish_visit(user_id).await;
        Ok(VisitOutcome::Recorded { works })
    }

    /// Publishes `host:recommendation_visited` for a visit just recorded.
    /// It says whose suggestions may have changed, and not what they saw:
    /// events outlive the records a patron can delete.
    async fn publish_visit(&self, user_id: i64) {
        self.publish_engagement(
            crate::RECOMMENDATION_VISITED,
            serde_json::json!({ "userId": user_id }),
        )
        .await;
    }

    /// Publishes one of the host's own engagement events, best effort: the
    /// record it reports is already written. Its keys are random, since
    /// lists of events show them.
    async fn publish_engagement(&self, event_type: &'static str, payload: serde_json::Value) {
        let key = uuid::Uuid::new_v4().to_string();
        let spec = PublishDomainEventSpec {
            event_type: event_type.into(),
            schema_version: 1,
            correlation_id: key.clone(),
            dedup_key: format!("{event_type}:{key}"),
            payload: payload.to_string(),
            ordering_key: key,
            ..PublishDomainEventSpec::default()
        };
        if let Err(err) = self.publish_domain_event(spec).await {
            tracing::warn!(event = event_type, error = %err, "could not publish an engagement event");
        }
    }

    /// The works `user_id` was shown under `at`, in id order; none when no
    /// such message was recorded for them.
    ///
    /// # Errors
    ///
    /// Returns the read error.
    pub async fn engagement_exposed_works(
        &self,
        user_id: i64,
        at: &Attribution,
    ) -> Result<Vec<String>> {
        match self.exposure(user_id, at).await? {
            Some(row) => self.exposed_works(&row.id).await,
            None => Ok(Vec::new()),
        }
    }

    /// The works one exposure showed, in id order.
    ///
    /// # Errors
    ///
    /// Returns the read error.
    async fn exposed_works(&self, exposure_id: &str) -> Result<Vec<String>> {
        Ok(engagement_exposure_works::Entity::find()
            .filter(engagement_exposure_works::Column::ExposureId.eq(exposure_id))
            .order_by_asc(engagement_exposure_works::Column::WorkId)
            .all(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .into_iter()
            .map(|row| row.work_id)
            .collect())
    }

    /// Counts what happened to `work_id` for the latest visit to it, if
    /// that was within [`CONVERSION_WINDOW_DAYS`].
    ///
    /// Each kind counts once for a patron and work, for one visit only, so
    /// a book reached from two messages is not counted twice.
    ///
    /// # Arguments
    ///
    /// * `work_id` - The work.
    /// * `user_id` - Who did it; `None` when it happened for the whole
    ///   library (an acquisition), which counts for everyone who had
    ///   visited the work.
    /// * `kind` - What happened.
    /// * `at` - When it happened. Visits after it do not count.
    ///
    /// # Returns
    ///
    /// The conversions counted now.
    ///
    /// # Errors
    ///
    /// An error when a read or a batch fails. Trying again counts nothing
    /// twice.
    pub async fn record_engagement_conversion(
        &self,
        work_id: &str,
        user_id: Option<i64>,
        kind: ConversionKind,
        at: DateTime<Utc>,
    ) -> Result<Vec<Conversion>> {
        use engagement_exposure_works::Column as WorkColumn;
        let exposures: Vec<String> = super::library_model::find_chunked_paged::<
            engagement_exposure_works::Entity,
            _,
        >(
            self,
            &[work_id.to_owned()],
            &[WorkColumn::ExposureId, WorkColumn::WorkId],
            |chunk| {
                engagement_exposure_works::Entity::find()
                    .filter(WorkColumn::WorkId.is_in(chunk.to_vec()))
            },
        )
        .await?
        .into_iter()
        .map(|row| row.exposure_id)
        .collect();
        if exposures.is_empty() {
            return Ok(Vec::new());
        }
        let from = (at - Duration::days(CONVERSION_WINDOW_DAYS)).to_rfc3339();
        let until = at.to_rfc3339();
        let mut visited = super::library_model::find_chunked_paged::<
            engagement_exposures::Entity,
            _,
        >(
            self,
            &exposures,
            &[engagement_exposures::Column::Id],
            |chunk| {
                let query = engagement_exposures::Entity::find()
                    .filter(engagement_exposures::Column::Id.is_in(chunk.to_vec()))
                    .filter(engagement_exposures::Column::VisitedAt.gt(&from))
                    .filter(engagement_exposures::Column::VisitedAt.lte(&until));
                match user_id {
                    Some(user) => query.filter(engagement_exposures::Column::UserId.eq(user)),
                    None => query,
                }
            },
        )
        .await?;
        visited.sort_by(|a, b| b.visited_at.cmp(&a.visited_at).then(a.id.cmp(&b.id)));
        let mut patrons = BTreeSet::new();
        let mut counted = Vec::new();
        for row in visited {
            if !patrons.insert(row.user_id) {
                continue;
            }
            let attribution = stored_attribution(&row)?;
            let surface = Surface::parse(&row.surface).ok_or_else(|| {
                LibraryError::Invalid(format!("stored surface `{}` is unknown", row.surface))
            })?;
            if self
                .count_conversion(&row, &attribution, surface, work_id, kind, &until)
                .await?
            {
                self.publish_engagement(
                    crate::RECOMMENDATION_CONVERTED,
                    serde_json::json!({
                        "kind": kind.as_str(),
                        "surface": surface.as_str(),
                        "campaign": attribution.campaign(),
                        "run": attribution.run(),
                    }),
                )
                .await;
                counted.push(Conversion {
                    user_id: row.user_id,
                    attribution,
                    surface,
                });
            }
        }
        Ok(counted)
    }

    /// Writes one conversion and counts it.
    ///
    /// # Returns
    ///
    /// Whether it was new.
    ///
    /// # Errors
    ///
    /// An error when the batch fails.
    async fn count_conversion(
        &self,
        row: &engagement_exposures::Model,
        attribution: &Attribution,
        surface: Surface,
        work_id: &str,
        kind: ConversionKind,
        at: &str,
    ) -> Result<bool> {
        let batch_id = uuid::Uuid::new_v4().to_string();
        let recorded = "EXISTS (SELECT 1 FROM engagement_conversions WHERE user_id = ? \
             AND work_id = ? AND kind = ? AND batch_id = ?)";
        let this = vec![
            batch::int(row.user_id),
            batch::text(work_id),
            batch::text(kind.as_str()),
            batch::text(&batch_id),
        ];
        let mut statements = vec![
            lock_consent(row.user_id),
            // The exposure is read again here: a patron who turned
            // recording off meanwhile has none. An administrator
            // who did leaves it, so the switches are asked too.
            batch::exec(
                &format!(
                    "INSERT OR IGNORE INTO engagement_conversions \
                     (user_id, work_id, kind, exposure_id, batch_id, created_at) \
                     SELECT user_id, ?, ?, id, ?, ? FROM engagement_exposures \
                     WHERE id = ? AND {RECORDS_VISITS}"
                ),
                vec![
                    batch::text(work_id),
                    batch::text(kind.as_str()),
                    batch::text(&batch_id),
                    batch::text(at),
                    batch::text(&row.id),
                    batch::int(row.user_id),
                ],
            ),
            count(
                attribution,
                surface,
                kind.column(),
                recorded,
                this.clone(),
            ),
        ];
        // A converted visit is no seed any more, so a taste that counts it
        // is old.
        let mut counted = this;
        counted.push(batch::int(row.user_id));
        statements.extend(taste_input_bump_when(
            TasteInputKey::Subject(&DiscoverSubject::User(row.user_id).key()),
            &format!(
                "{recorded} AND EXISTS \
                 (SELECT 1 FROM engagement_consents WHERE user_id = ? AND taste = 1)"
            ),
            counted,
        ));
        let reply = self
            .execute_host_batch(batch::request(
                &format!("engagement-conversion-{batch_id}"),
                statements,
            ))
            .await?;
        Ok(batch::rows_affected(&reply, 1) == 1)
    }

    /// The works whose visits may count toward the taste of `user_id`,
    /// newest visit first: at most [`MAX_TASTE_VISITS`], and none that they
    /// went on to wish for, get or play, since that says more by itself and
    /// is already counted.
    ///
    /// # Returns
    ///
    /// Nothing unless the patron allows it and the library records visits.
    ///
    /// # Errors
    ///
    /// Returns the read error.
    pub async fn engagement_taste_visits(&self, user_id: i64) -> Result<Vec<String>> {
        if !self.engagement_consent(user_id).await?.taste
            || !self.engagement_settings().await?.visits
        {
            return Ok(Vec::new());
        }
        // One work a visit counts: a page about several titles says which
        // series or person drew them, not which book.
        let visited = engagement_exposures::Entity::find()
            .filter(engagement_exposures::Column::UserId.eq(user_id))
            .filter(engagement_exposures::Column::VisitedAt.is_not_null())
            .order_by_desc(engagement_exposures::Column::VisitedAt)
            .order_by_asc(engagement_exposures::Column::Id)
            .limit(MAX_TASTE_VISITS * 4)
            .all(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        let limit = usize::try_from(MAX_TASTE_VISITS).unwrap_or(usize::MAX);
        let mut works: Vec<String> = Vec::new();
        for row in visited {
            if works.len() >= limit {
                break;
            }
            let shown = self.exposed_works(&row.id).await?;
            let [work] = shown.as_slice() else {
                continue;
            };
            if works.contains(work) {
                continue;
            }
            let followed = engagement_conversions::Entity::find()
                .filter(engagement_conversions::Column::UserId.eq(user_id))
                .filter(engagement_conversions::Column::WorkId.eq(work))
                .one(&self.db)
                .await
                .map_err(LibraryError::Orm)?
                .is_some();
            if !followed {
                works.push(work.clone());
            }
        }
        Ok(works)
    }

    /// Records that a message of the run in `at` goes out to `user_id` with
    /// an open image. That they were sent one in the run is kept, so that a
    /// run says how many patrons it is about, but not which image is theirs.
    /// Nothing is kept when they, or the administrators, turned opens off
    /// while the message was on its way.
    ///
    /// # Arguments
    ///
    /// * `user_id` - Whose message it is.
    /// * `nonce` - The image's random number.
    /// * `expires_at` - When it stops counting; kept as a date.
    ///
    /// # Errors
    ///
    /// An error when the batch fails.
    pub async fn record_open_image(
        &self,
        user_id: i64,
        at: &Attribution,
        nonce: &[u8; 16],
        expires_at: DateTime<Utc>,
        now: DateTime<Utc>,
    ) -> Result<()> {
        let hash = nonce_hash(nonce);
        let batch_id = uuid::Uuid::new_v4().to_string();
        self.execute_host_batch(batch::request(
            &format!("engagement-image-{batch_id}"),
            vec![
                lock_consent(user_id),
                batch::exec(
                    &format!(
                        "INSERT INTO engagement_open_images \
                         (nonce_hash, campaign, run, expires_on) \
                         SELECT ?, ?, ?, ? WHERE {ESTIMATES_OPENS}"
                    ),
                    vec![
                        batch::text(&hash),
                        batch::text(at.campaign()),
                        batch::text(at.run()),
                        batch::text(&expires_at.date_naive().to_string()),
                        batch::int(user_id),
                    ],
                ),
                totals_row(at, Surface::Email, &now.to_rfc3339()),
                count(
                    at,
                    Surface::Email,
                    "open_images",
                    "EXISTS (SELECT 1 FROM engagement_open_images WHERE nonce_hash = ?)",
                    vec![batch::text(&hash)],
                ),
                batch::exec(
                    "INSERT OR IGNORE INTO engagement_open_patrons \
                     (user_id, campaign, run, batch_id, sent_on) SELECT ?, ?, ?, ?, ? \
                     WHERE EXISTS (SELECT 1 FROM engagement_open_images WHERE nonce_hash = ?)",
                    vec![
                        batch::int(user_id),
                        batch::text(at.campaign()),
                        batch::text(at.run()),
                        batch::text(&batch_id),
                        batch::text(&now.date_naive().to_string()),
                        batch::text(&hash),
                    ],
                ),
                count(
                    at,
                    Surface::Email,
                    "open_patrons",
                    "EXISTS (SELECT 1 FROM engagement_open_patrons \
                     WHERE user_id = ? AND campaign = ? AND run = ? AND batch_id = ?)",
                    vec![
                        batch::int(user_id),
                        batch::text(at.campaign()),
                        batch::text(at.run()),
                        batch::text(&batch_id),
                    ],
                ),
            ],
        ))
        .await?;
        Ok(())
    }

    /// Counts the first fetch of an open image, while the administrators
    /// allow it.
    ///
    /// # Returns
    ///
    /// Whether it was counted.
    ///
    /// # Errors
    ///
    /// An error when the batch fails.
    pub async fn record_open_image_fetched(&self, image: &OpenedImage) -> Result<bool> {
        // The placement plays no part in a run's totals.
        let Some(at) = Attribution::new(&image.campaign, &image.run, "message") else {
            return Ok(false);
        };
        let hash = nonce_hash(&image.nonce);
        let batch_id = uuid::Uuid::new_v4().to_string();
        let reply = self
            .execute_host_batch(batch::request(
                &format!("engagement-open-{batch_id}"),
                vec![
                    batch::exec(
                        "UPDATE engagement_open_images SET opened_batch = ? \
                         WHERE nonce_hash = ? AND opened_batch IS NULL AND EXISTS \
                         (SELECT 1 FROM engagement_settings WHERE opens = 1)",
                        vec![batch::text(&batch_id), batch::text(&hash)],
                    ),
                    count(
                        &at,
                        Surface::Email,
                        "opens",
                        "EXISTS (SELECT 1 FROM engagement_open_images \
                         WHERE nonce_hash = ? AND opened_batch = ?)",
                        vec![batch::text(&hash), batch::text(&batch_id)],
                    ),
                ],
            ))
            .await?;
        Ok(batch::rows_affected(&reply, 0) == 1)
    }

    /// The totals of the newest campaign runs, newest first.
    ///
    /// # Arguments
    ///
    /// * `limit` - Most runs to read.
    ///
    /// # Errors
    ///
    /// Returns the read error, or [`LibraryError::Invalid`] for a stored
    /// row that does not read.
    pub async fn engagement_totals(&self, limit: u64) -> Result<Vec<RunTotals>> {
        engagement_totals::Entity::find()
            .order_by_desc(engagement_totals::Column::FirstAt)
            .order_by_asc(engagement_totals::Column::Campaign)
            .order_by_asc(engagement_totals::Column::Run)
            .order_by_asc(engagement_totals::Column::Surface)
            .limit(limit)
            .all(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .into_iter()
            .map(|row| {
                Ok(RunTotals {
                    surface: Surface::parse(&row.surface).ok_or_else(|| {
                        LibraryError::Invalid(format!(
                            "stored surface `{}` is unknown",
                            row.surface
                        ))
                    })?,
                    first_at: stored_time(&row.first_at)?,
                    campaign: row.campaign,
                    run: row.run,
                    patrons: row.patrons,
                    exposures: row.exposures,
                    visits: row.visits,
                    wishes: row.wishes,
                    acquisitions: row.acquisitions,
                    starts: row.starts,
                    finishes: row.finishes,
                    open_patrons: row.open_patrons,
                    open_images: row.open_images,
                    opens: row.opens,
                })
            })
            .collect()
    }

    /// Deletes what is due: exposures, visits and what followed after
    /// [`ENGAGEMENT_RETENTION_DAYS`], with who was sent an open image, open
    /// images once they stop counting,
    /// and totals after [`ENGAGEMENT_TOTALS_RETENTION_DAYS`].
    ///
    /// # Returns
    ///
    /// How many exposures were deleted.
    ///
    /// # Errors
    ///
    /// An error when the batch fails; nothing is deleted then.
    pub async fn prune_engagement(&self, now: DateTime<Utc>) -> Result<u64> {
        let cutoff = (now - Duration::days(ENGAGEMENT_RETENTION_DAYS)).to_rfc3339();
        let patrons = (now - Duration::days(ENGAGEMENT_RETENTION_DAYS))
            .date_naive()
            .to_string();
        let totals = (now - Duration::days(ENGAGEMENT_TOTALS_RETENTION_DAYS)).to_rfc3339();
        let due = "(SELECT id FROM engagement_exposures WHERE created_at < ?)";
        let reply = self
            .execute_host_batch(batch::request(
                &format!("engagement-prune-{}", uuid::Uuid::new_v4()),
                vec![
                    batch::exec(
                        &format!("DELETE FROM engagement_conversions WHERE exposure_id IN {due}"),
                        vec![batch::text(&cutoff)],
                    ),
                    batch::exec(
                        &format!(
                            "DELETE FROM engagement_exposure_works WHERE exposure_id IN {due}"
                        ),
                        vec![batch::text(&cutoff)],
                    ),
                    batch::exec(
                        "DELETE FROM engagement_exposures WHERE created_at < ?",
                        vec![batch::text(&cutoff)],
                    ),
                    batch::exec(
                        "DELETE FROM engagement_open_images WHERE expires_on < ?",
                        vec![batch::text(&now.date_naive().to_string())],
                    ),
                    batch::exec(
                        "DELETE FROM engagement_open_patrons WHERE sent_on < ?",
                        vec![batch::text(&patrons)],
                    ),
                    batch::exec(
                        "DELETE FROM engagement_totals WHERE first_at < ?",
                        vec![batch::text(&totals)],
                    ),
                ],
            ))
            .await?;
        Ok(batch::rows_affected(&reply, 2))
    }
}

/// How an open image's random number is stored.
fn nonce_hash(nonce: &[u8; 16]) -> String {
    hash_token(&uuid::Uuid::from_bytes(*nonce).to_string())
}
