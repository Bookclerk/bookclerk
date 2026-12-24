//! What a caller sends the stats routes, read sans IO.
//!
//! The bodies of `PATCH /api/stats/settings` and `PUT /api/stats/goal` and
//! the `period` and `tz` of the stats pages are a signed-in patron's bytes.
//! The `parse_*` functions here do the same read and the same checks as the
//! routes, over the raw bytes; the `stats_request` fuzz target and its
//! corpus replay drive them (`docs/contributing/fuzzing.md`).

use serde::{Deserialize, Deserializer};

use super::listening_stats::{
    GoalKind, ListeningGoal, ListeningSettingsEdit, StatsZone, MAX_GOAL_TARGET,
};
use super::taste_request::object_body;
use crate::{LibraryError, Result};

/// Most hours a library may aim for together in a year.
pub const MAX_SHARED_GOAL_HOURS: u32 = 1_000_000;

/// The stretch of time a stats page covers, in the reader's own days.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum StatsPeriod {
    /// The last 7 days, today included.
    Week,
    /// The last 30 days, today included.
    #[default]
    Month,
    /// This calendar year.
    Year,
    /// The whole history.
    All,
}

impl StatsPeriod {
    /// The period of a name; `None` for any other text.
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "week" => Some(Self::Week),
            "month" => Some(Self::Month),
            "year" => Some(Self::Year),
            "all" => Some(Self::All),
            _ => None,
        }
    }
}

/// The period and zone a stats page is asked for.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StatsAsk {
    /// The period; a month when none is given.
    pub period: StatsPeriod,
    /// The reader's zone; `None` to use the one they saved.
    pub zone: Option<StatsZone>,
}

/// Checks the `period` and `tz` of a stats page.
///
/// # Errors
///
/// Returns [`LibraryError::Invalid`] for a period that is none of `week`,
/// `month`, `year` and `all`, or a zone the zone data does not have.
pub fn parse_stats_query(period: Option<&str>, zone: Option<&str>) -> Result<StatsAsk> {
    let period = match period {
        Some(name) => StatsPeriod::parse(name).ok_or_else(|| {
            LibraryError::Invalid("a period is week, month, year or all".to_string())
        })?,
        None => StatsPeriod::default(),
    };
    Ok(StatsAsk {
        period,
        zone: zone.map(known_zone).transpose()?,
    })
}

/// The zone of a name.
fn known_zone(name: &str) -> Result<StatsZone> {
    StatsZone::parse(name)
        .ok_or_else(|| LibraryError::Invalid("that is not the name of a time zone".to_string()))
}

/// A goal as a patron writes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, utoipa::ToSchema)]
// Read by the schema; JSON reads the body through its shadow below.
#[serde(deny_unknown_fields)]
pub struct GoalBody {
    /// What it counts.
    pub kind: GoalKind,
    /// How many in a calendar year.
    #[schema(minimum = 1, maximum = 8784, example = 12)]
    pub target: u32,
}

/// Body of `PATCH /api/stats/settings`: each field left out stays as it is.
#[derive(Debug, Default, Clone, PartialEq, Eq, utoipa::ToSchema)]
// Read by the schema; JSON reads the body through its shadow below.
#[serde(deny_unknown_fields)]
pub struct StatsSettingsBody {
    /// IANA name of the zone the caller's days are counted in, as their
    /// browser reports it.
    #[schema(example = "Europe/Paris")]
    pub time_zone: Option<String>,
    /// Their goal for the year; `null` to have none.
    #[serde(default)]
    #[schema(value_type = Option<GoalBody>)]
    pub goal: Option<Option<GoalBody>>,
    /// `true` once they answered the note that patrons see each other's
    /// listening; `false` changes nothing.
    #[schema(example = true)]
    pub notice_seen: Option<bool>,
}

impl StatsSettingsBody {
    /// Checks the body and gives the change it asks for.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Invalid`] for a zone that does not exist or
    /// a goal outside 1 to [`MAX_GOAL_TARGET`].
    pub fn validate(self) -> Result<ListeningSettingsEdit> {
        let goal = match self.goal {
            Some(Some(goal)) if !(1..=MAX_GOAL_TARGET).contains(&goal.target) => {
                return Err(LibraryError::Invalid(format!(
                    "a goal is from 1 to {MAX_GOAL_TARGET}"
                )));
            }
            Some(goal) => Some(goal.map(|goal| ListeningGoal {
                kind: goal.kind,
                target: goal.target,
            })),
            None => None,
        };
        Ok(ListeningSettingsEdit {
            time_zone: self.time_zone.as_deref().map(known_zone).transpose()?,
            goal,
            notice_seen: self.notice_seen == Some(true),
        })
    }
}

/// Body of `PUT /api/stats/goal`: what the library aims for together.
#[derive(Debug, Clone, Copy, PartialEq, Eq, utoipa::ToSchema)]
// Read by the schema; JSON reads the body through its shadow below.
#[serde(deny_unknown_fields)]
pub struct SharedGoalBody {
    /// Hours of listening in a calendar year, over every patron who shares
    /// theirs; `null` to have no shared goal.
    #[schema(required, minimum = 1, maximum = 1_000_000, example = 500)]
    pub hours: Option<u32>,
}

impl SharedGoalBody {
    /// Checks the body and gives the hours it asks for.
    ///
    /// # Errors
    ///
    /// Returns [`LibraryError::Invalid`] for hours outside 1 to
    /// [`MAX_SHARED_GOAL_HOURS`].
    pub fn validate(self) -> Result<Option<u32>> {
        match self.hours {
            Some(hours) if !(1..=MAX_SHARED_GOAL_HOURS).contains(&hours) => {
                Err(LibraryError::Invalid(format!(
                    "a shared goal is from 1 to {MAX_SHARED_GOAL_HOURS} hours"
                )))
            }
            hours => Ok(hours),
        }
    }
}

/// The kinds of goal as JSON writes them.
#[derive(Deserialize)]
#[serde(remote = "GoalKind", rename_all = "snake_case")]
enum GoalKindName {
    /// See [`GoalKind::Books`].
    Books,
    /// See [`GoalKind::Hours`].
    Hours,
}

/// The fields of [`GoalBody`] as JSON reads them.
#[derive(Deserialize)]
#[serde(remote = "GoalBody", deny_unknown_fields)]
struct GoalFields {
    /// See [`GoalBody::kind`].
    #[serde(with = "GoalKindName")]
    kind: GoalKind,
    /// See [`GoalBody::target`].
    target: u32,
}

object_body!(GoalBody, GoalFields, "a goal object");

/// The fields of [`StatsSettingsBody`] as JSON reads them.
#[derive(Deserialize)]
#[serde(remote = "StatsSettingsBody", deny_unknown_fields)]
struct StatsSettingsFields {
    /// See [`StatsSettingsBody::time_zone`].
    time_zone: Option<String>,
    /// See [`StatsSettingsBody::goal`].
    #[serde(default, deserialize_with = "present")]
    goal: Option<Option<GoalBody>>,
    /// See [`StatsSettingsBody::notice_seen`].
    notice_seen: Option<bool>,
}

object_body!(
    StatsSettingsBody,
    StatsSettingsFields,
    "a stats settings object"
);

/// The fields of [`SharedGoalBody`] as JSON reads them.
#[derive(Deserialize)]
#[serde(remote = "SharedGoalBody", deny_unknown_fields)]
struct SharedGoalFields {
    /// See [`SharedGoalBody::hours`].
    #[serde(deserialize_with = "written")]
    hours: Option<u32>,
}

object_body!(SharedGoalBody, SharedGoalFields, "a shared goal object");

/// Reads a field that is present, `null` included, as `Some`.
fn present<'de, D>(deserializer: D) -> std::result::Result<Option<Option<GoalBody>>, D::Error>
where
    D: Deserializer<'de>,
{
    Ok(Some(Option::<GoalBody>::deserialize(deserializer)?))
}

/// Reads a field that may be `null` but must be written.
fn written<'de, D>(deserializer: D) -> std::result::Result<Option<u32>, D::Error>
where
    D: Deserializer<'de>,
{
    Option::<u32>::deserialize(deserializer)
}

/// Parses and checks a `PATCH /api/stats/settings` body from its raw bytes,
/// the way the route reads it.
///
/// # Errors
///
/// Returns [`LibraryError::Invalid`] for bytes that are not the body's JSON
/// shape (unknown or repeated fields, wrong types) or a value
/// [`StatsSettingsBody::validate`] refuses.
pub fn parse_stats_settings_request(body: &[u8]) -> Result<ListeningSettingsEdit> {
    serde_json::from_slice::<StatsSettingsBody>(body)
        .map_err(|err| LibraryError::Invalid(format!("stats settings body: {err}")))?
        .validate()
}

/// Parses and checks a `PUT /api/stats/goal` body from its raw bytes, the
/// way the route reads it.
///
/// # Errors
///
/// Returns [`LibraryError::Invalid`] for bytes that are not the body's JSON
/// shape (`hours` left out included) or hours
/// [`SharedGoalBody::validate`] refuses.
pub fn parse_shared_goal_request(body: &[u8]) -> Result<Option<u32>> {
    serde_json::from_slice::<SharedGoalBody>(body)
        .map_err(|err| LibraryError::Invalid(format!("shared goal body: {err}")))?
        .validate()
}
