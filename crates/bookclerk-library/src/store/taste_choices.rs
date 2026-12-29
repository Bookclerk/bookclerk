//! A patron's own corrections to their taste profile.
//!
//! The taste profile (`bookclerk_discover::SemanticProfile`) is derived:
//! every candidate fetch builds it again from the patron's books, listening
//! and wishes. What the patron says about it is not, and is kept here so a
//! rebuild never loses it:
//!
//! - an axis they renamed or weighted (`discover_taste_axis_choices`), by
//!   the axis's stable id;
//! - works they asked to leave out (`discover_taste_exclusions`);
//! - whether the library's shelves may stand in while they have few books
//!   of their own (`discover_taste_settings`).
//!
//! A name is applied when the profile is read; the rest changes how the
//! profile is built. See `docs/internals/discovery.md`, *My Taste*.

use std::collections::BTreeSet;

use chrono::{DateTime, Utc};
use sea_orm::{ColumnTrait, EntityTrait, PaginatorTrait, QueryFilter};
use sha2::{Digest, Sha256};

use super::discover::DiscoverSubject;
use super::person_records::subject_change;
use super::{now_str, parse_dt, LibraryStore};
use crate::entities::{
    discover_taste_axis_choices, discover_taste_exclusions, discover_taste_settings,
};
use crate::error::{LibraryError, Result};
use crate::store_support::batch;
use bookclerk_node_proto::PersonKind;

/// Most characters a patron's name for an axis may have.
pub const MAX_TASTE_AXIS_NAME_CHARS: usize = 60;

/// Most works one patron may leave out of their taste.
pub const MAX_TASTE_EXCLUSIONS: u64 = 500;

/// Most axis choices one patron keeps. A choice for an axis that is gone
/// waits in case the axis comes back; past this many, those are dropped
/// to make room for a choice on a current axis.
pub const MAX_TASTE_AXIS_CHOICES: u64 = 64;

/// Most characters after `ax_` an axis id may have.
const MAX_AXIS_ID_TAIL: usize = 40;

/// Most characters a work id may have.
const MAX_WORK_ID_CHARS: usize = 64;

/// The stable id of one axis of a taste profile: `ax_` and up to 40 ASCII
/// letters, digits or underscores.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TasteAxisId(String);

impl TasteAxisId {
    /// Parses an axis id from untrusted text.
    ///
    /// # Returns
    ///
    /// `None` unless the text is `ax_` followed by 1 to 40 ASCII letters,
    /// digits or underscores.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let tail = text.strip_prefix("ax_")?;
        let valid = !tail.is_empty()
            && tail.len() <= MAX_AXIS_ID_TAIL
            && tail
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_');
        valid.then(|| Self(text.to_string()))
    }

    /// The id as text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The id of a work a patron leaves out: up to 64 ASCII letters, digits
/// or hyphens (a `works.id`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TasteWorkId(String);

impl TasteWorkId {
    /// Parses a work id from untrusted text.
    ///
    /// # Returns
    ///
    /// `None` unless the text is 1 to 64 ASCII letters, digits or hyphens.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let valid = !text.is_empty()
            && text.len() <= MAX_WORK_ID_CHARS
            && text
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-');
        valid.then(|| Self(text.to_string()))
    }

    /// The id as text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// How much a patron wants one axis of their taste to count.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Default,
    serde::Serialize,
    serde::Deserialize,
    utoipa::ToSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum TasteImportance {
    /// Count it less than its evidence says.
    Less,
    /// Count it as its evidence says.
    #[default]
    Usual,
    /// Count it more than its evidence says.
    More,
}

impl TasteImportance {
    /// The stored text.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Less => "less",
            Self::Usual => "usual",
            Self::More => "more",
        }
    }

    /// Parses the stored text.
    ///
    /// # Returns
    ///
    /// `None` for any other text.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "less" => Some(Self::Less),
            "usual" => Some(Self::Usual),
            "more" => Some(Self::More),
            _ => None,
        }
    }

    /// What the axis's strength is multiplied by when a ranking weighs it:
    /// 0.5, 1 or 1.5. First settings, not measured.
    #[must_use]
    pub fn factor(self) -> f32 {
        match self {
            Self::Less => 0.5,
            Self::Usual => 1.0,
            Self::More => 1.5,
        }
    }
}

/// Whether the library's shelves may stand in for a patron's taste while
/// they have few books of their own.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Default,
    serde::Serialize,
    serde::Deserialize,
    utoipa::ToSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum LibraryPrior {
    /// The library's books blend in until the patron has enough of their own.
    #[default]
    On,
    /// Only the patron's own books and wishes make their taste.
    Off,
}

impl LibraryPrior {
    /// The stored text.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::On => "on",
            Self::Off => "off",
        }
    }

    /// Parses the stored text; anything but `off` reads as on.
    #[must_use]
    pub fn parse(text: &str) -> Self {
        if text == "off" {
            Self::Off
        } else {
            Self::On
        }
    }
}

/// A patron's choice for one axis.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TasteAxisChoice {
    /// The axis.
    pub axis_id: TasteAxisId,
    /// The patron's name for it; `None` keeps the profile's.
    pub name: Option<String>,
    /// How much it should count.
    pub importance: TasteImportance,
}

/// Everything one patron has said about their taste.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TasteChoices {
    /// Their axis choices, in axis id order.
    pub axes: Vec<TasteAxisChoice>,
    /// The works they left out.
    pub excluded: BTreeSet<String>,
    /// Whether the library's shelves may stand in.
    pub library_prior: LibraryPrior,
    /// When an exclusion or [`Self::library_prior`] last changed; `None`
    /// when they never did.
    pub changed_at: Option<DateTime<Utc>>,
}

impl TasteChoices {
    /// The choice for `axis_id`, when there is one.
    #[must_use]
    pub fn axis(&self, axis_id: &str) -> Option<&TasteAxisChoice> {
        self.axes
            .iter()
            .find(|choice| choice.axis_id.as_str() == axis_id)
    }

    /// A short key of what changes how the taste is built: the works left
    /// out and [`Self::library_prior`]. Names and weights are not part of
    /// it; they are applied to a built profile. A profile built under
    /// another key is out of date.
    ///
    /// # Returns
    ///
    /// The first 16 hex digits of a SHA-256 over those choices.
    #[must_use]
    pub fn build_key(&self) -> String {
        let mut digest = Sha256::new();
        digest.update(self.library_prior.as_str().as_bytes());
        for work in &self.excluded {
            digest.update([0]);
            digest.update(work.as_bytes());
        }
        let mut key = hex::encode(digest.finalize());
        key.truncate(16);
        key
    }

    /// Whether the patron has said anything at all.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.axes.is_empty() && self.excluded.is_empty() && self.library_prior == LibraryPrior::On
    }
}

/// A change to one axis choice: each field left `None` stays as it is.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TasteAxisChange {
    /// `Some(Some(name))` renames the axis, `Some(None)` gives back the
    /// profile's name.
    pub name: Option<Option<String>>,
    /// A new importance.
    pub importance: Option<TasteImportance>,
}

/// `name` trimmed, with runs of white space made one space.
///
/// # Errors
///
/// [`LibraryError::Invalid`] when nothing is left or it is longer than
/// [`MAX_TASTE_AXIS_NAME_CHARS`].
pub fn clean_name(name: &str) -> Result<String> {
    let cleaned = name.split_whitespace().collect::<Vec<_>>().join(" ");
    if cleaned.is_empty() {
        return Err(LibraryError::Invalid(
            "an axis name cannot be empty".to_string(),
        ));
    }
    if cleaned.chars().count() > MAX_TASTE_AXIS_NAME_CHARS {
        return Err(LibraryError::Invalid(format!(
            "an axis name has at most {MAX_TASTE_AXIS_NAME_CHARS} characters"
        )));
    }
    if cleaned.chars().any(char::is_control) {
        return Err(LibraryError::Invalid(
            "an axis name cannot hold control characters".to_string(),
        ));
    }
    Ok(cleaned)
}

/// The statement that records a change to how `subject_key`'s taste is
/// built, keeping its library setting, the one that creates the row when
/// there was none, and the bump of the subject's input revision
/// (`taste_inputs`), which fences a taste being built on the change.
fn touch_settings(subject_key: &str, now: &str) -> Vec<bookclerk_plugin_abi::TypedDbStatement> {
    let mut statements = vec![
        batch::exec(
            "UPDATE discover_taste_settings SET changed_at = ? WHERE subject_key = ?",
            vec![batch::text(now), batch::text(subject_key)],
        ),
        batch::exec(
            "INSERT OR IGNORE INTO discover_taste_settings \
             (subject_key, library_prior, changed_at) VALUES (?, ?, ?)",
            vec![
                batch::text(subject_key),
                batch::text(LibraryPrior::On.as_str()),
                batch::text(now),
            ],
        ),
    ];
    statements.extend(super::taste_inputs::taste_input_bump(
        super::taste_inputs::TasteInputKey::Subject(subject_key),
    ));
    statements
}

impl LibraryStore {
    /// Only what `subject` set for the axes of their profile: what weighs a
    /// profile for a list, which has no use for the works left out. The
    /// other fields of the answer are as for a subject who set nothing.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn taste_weights(&self, subject: &DiscoverSubject) -> Result<TasteChoices> {
        let mut page = super::keyset::result_page(self);
        Ok(TasteChoices {
            axes: self.taste_axis_choices(subject, &mut page).await?,
            excluded: std::collections::BTreeSet::new(),
            library_prior: LibraryPrior::On,
            changed_at: None,
        })
    }

    /// `subject`'s axis choices in axis id order, read in pages of `page`
    /// rows, which narrows when a reply is refused as too large.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    async fn taste_axis_choices(
        &self,
        subject: &DiscoverSubject,
        page: &mut u64,
    ) -> Result<Vec<TasteAxisChoice>> {
        Ok(super::keyset::read_keyset_pages(
            self,
            discover_taste_axis_choices::Entity::find()
                .filter(discover_taste_axis_choices::Column::SubjectKey.eq(subject.key())),
            &[discover_taste_axis_choices::Column::AxisId],
            page,
        )
        .await?
        .into_iter()
        .filter_map(|row| {
            Some(TasteAxisChoice {
                axis_id: TasteAxisId::parse(&row.axis_id)?,
                name: row.name.filter(|name| !name.is_empty()),
                importance: TasteImportance::parse(&row.importance).unwrap_or_default(),
            })
        })
        .collect())
    }

    /// Everything `subject` has said about their taste.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn taste_choices(&self, subject: &DiscoverSubject) -> Result<TasteChoices> {
        let key = subject.key();
        let mut page = super::keyset::result_page(self);
        let axes = self.taste_axis_choices(subject, &mut page).await?;
        let excluded = super::keyset::read_keyset_pages(
            self,
            discover_taste_exclusions::Entity::find()
                .filter(discover_taste_exclusions::Column::SubjectKey.eq(key.clone())),
            &[discover_taste_exclusions::Column::WorkId],
            &mut page,
        )
        .await?
        .into_iter()
        .map(|row| row.work_id)
        .collect();
        let settings = discover_taste_settings::Entity::find_by_id(key)
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        Ok(TasteChoices {
            axes,
            excluded,
            library_prior: settings.as_ref().map_or(LibraryPrior::On, |row| {
                LibraryPrior::parse(&row.library_prior)
            }),
            changed_at: settings.map(|row| parse_dt(&row.changed_at)),
        })
    }

    /// Changes `subject`'s choice for one axis. A choice back at the
    /// profile's name and the usual importance is removed.
    ///
    /// # Arguments
    ///
    /// * `subject` - Whose taste it is.
    /// * `axis_id` - The axis.
    /// * `change` - What changes.
    /// * `current` - The axes of the subject's current profile. When the
    ///   subject already keeps [`MAX_TASTE_AXIS_CHOICES`] choices, those
    ///   for axes not among these are dropped to make room.
    ///
    /// # Returns
    ///
    /// The choice as stored, or `None` when it was removed.
    ///
    /// # Errors
    ///
    /// [`LibraryError::Invalid`] for a name that is empty, too long or holds
    /// control characters, or when no room can be made; otherwise the
    /// database error.
    pub async fn set_taste_axis_choice(
        &self,
        subject: &DiscoverSubject,
        axis_id: &TasteAxisId,
        change: TasteAxisChange,
        current: &[TasteAxisId],
    ) -> Result<Option<TasteAxisChoice>> {
        let key = subject.key();
        let existing = discover_taste_axis_choices::Entity::find_by_id((
            key.clone(),
            axis_id.as_str().to_string(),
        ))
        .one(&self.db)
        .await
        .map_err(LibraryError::Orm)?;
        let mut choice = TasteAxisChoice {
            axis_id: axis_id.clone(),
            name: existing.as_ref().and_then(|row| row.name.clone()),
            importance: existing
                .as_ref()
                .and_then(|row| TasteImportance::parse(&row.importance))
                .unwrap_or_default(),
        };
        if let Some(name) = change.name {
            choice.name = name.as_deref().map(clean_name).transpose()?;
        }
        if let Some(importance) = change.importance {
            choice.importance = importance;
        }
        let operation_id = format!("taste-axis-choice-{}", uuid::Uuid::new_v4());
        // A choice moves the subject's input revision with it: a feed
        // ranked by the choices before it is then seen as such, and a
        // ranking that started before it does not store its feed.
        let bump = || {
            super::taste_inputs::taste_input_bump(super::taste_inputs::TasteInputKey::Subject(&key))
        };
        if choice.name.is_none() && choice.importance == TasteImportance::Usual {
            let mut statements = vec![batch::exec(
                "DELETE FROM discover_taste_axis_choices WHERE subject_key = ? AND axis_id = ?",
                vec![batch::text(&key), batch::text(axis_id.as_str())],
            )];
            statements.extend(bump());
            self.execute_host_batch(batch::request(&operation_id, statements))
                .await?;
            return Ok(None);
        }
        if existing.is_none() {
            self.make_room_for_axis_choice(&key, current).await?;
        }
        let now = now_str();
        let mut statements = vec![
            batch::exec(
                "UPDATE discover_taste_axis_choices SET name = ?, importance = ?, \
                     updated_at = ? WHERE subject_key = ? AND axis_id = ?",
                vec![
                    batch::text_opt(choice.name.as_deref()),
                    batch::text(choice.importance.as_str()),
                    batch::text(&now),
                    batch::text(&key),
                    batch::text(axis_id.as_str()),
                ],
            ),
            batch::exec(
                "INSERT OR IGNORE INTO discover_taste_axis_choices \
                     (subject_key, axis_id, name, importance, updated_at) VALUES (?, ?, ?, ?, ?)",
                vec![
                    batch::text(&key),
                    batch::text(axis_id.as_str()),
                    batch::text_opt(choice.name.as_deref()),
                    batch::text(choice.importance.as_str()),
                    batch::text(&now),
                ],
            ),
        ];
        statements.extend(bump());
        self.execute_host_batch(batch::request(&operation_id, statements))
            .await?;
        Ok(Some(choice))
    }

    /// Drops `subject_key`'s choices for axes not in `current` when it
    /// already keeps [`MAX_TASTE_AXIS_CHOICES`].
    ///
    /// # Errors
    ///
    /// [`LibraryError::Invalid`] when every kept choice is for a current
    /// axis; otherwise the database error.
    async fn make_room_for_axis_choice(
        &self,
        subject_key: &str,
        current: &[TasteAxisId],
    ) -> Result<()> {
        let kept = discover_taste_axis_choices::Entity::find()
            .filter(discover_taste_axis_choices::Column::SubjectKey.eq(subject_key))
            .count(&self.db)
            .await
            .map_err(LibraryError::Orm)?;
        if kept < MAX_TASTE_AXIS_CHOICES {
            return Ok(());
        }
        let mut page = super::keyset::result_page(self);
        let gone: Vec<String> = super::keyset::read_keyset_pages(
            self,
            discover_taste_axis_choices::Entity::find()
                .filter(discover_taste_axis_choices::Column::SubjectKey.eq(subject_key)),
            &[discover_taste_axis_choices::Column::AxisId],
            &mut page,
        )
        .await?
        .into_iter()
        .map(|row| row.axis_id)
        .filter(|id| !current.iter().any(|axis| axis.as_str() == id))
        .collect();
        if gone.is_empty() {
            return Err(LibraryError::Invalid(format!(
                "a taste keeps at most {MAX_TASTE_AXIS_CHOICES} axis choices"
            )));
        }
        // One statement per row: the smallest database plugins take one
        // row and few arguments a statement.
        let statements = gone
            .iter()
            .map(|id| {
                batch::exec(
                    "DELETE FROM discover_taste_axis_choices WHERE subject_key = ? AND axis_id = ?",
                    vec![batch::text(subject_key), batch::text(id)],
                )
            })
            .collect::<Vec<_>>();
        let mut batches =
            super::write_batches::WriteBatches::new(self.db_capabilities(), "taste axis choice");
        let mut full = Vec::new();
        for statement in statements {
            full.extend(batches.push(statement)?);
        }
        full.extend(batches.finish());
        for statements in full {
            let operation_id = format!("taste-axis-choices-prune-{}", uuid::Uuid::new_v4());
            self.execute_host_batch(batch::request(&operation_id, statements))
                .await?;
        }
        Ok(())
    }

    /// Leaves `work_id` out of `subject`'s taste, or takes it back in.
    ///
    /// # Arguments
    ///
    /// * `subject` - Whose taste it is.
    /// * `work_id` - The work.
    /// * `excluded` - `true` to leave it out, `false` to take it back.
    ///
    /// # Returns
    ///
    /// Whether anything changed.
    ///
    /// # Errors
    ///
    /// [`LibraryError::Invalid`] when the subject already leaves out
    /// [`MAX_TASTE_EXCLUSIONS`] works; otherwise the database error.
    pub async fn set_taste_exclusion(
        &self,
        subject: &DiscoverSubject,
        work_id: &TasteWorkId,
        excluded: bool,
    ) -> Result<bool> {
        let key = subject.key();
        let present = discover_taste_exclusions::Entity::find_by_id((
            key.clone(),
            work_id.as_str().to_string(),
        ))
        .one(&self.db)
        .await
        .map_err(LibraryError::Orm)?
        .is_some();
        if present == excluded {
            return Ok(false);
        }
        if excluded {
            // Two requests at once can each pass this count; the cap still
            // bounds what one patron stores to within a few rows.
            let count = discover_taste_exclusions::Entity::find()
                .filter(discover_taste_exclusions::Column::SubjectKey.eq(key.clone()))
                .count(&self.db)
                .await
                .map_err(LibraryError::Orm)?;
            if count >= MAX_TASTE_EXCLUSIONS {
                return Err(LibraryError::Invalid(format!(
                    "a taste leaves out at most {MAX_TASTE_EXCLUSIONS} works"
                )));
            }
        }
        let now = now_str();
        let change = if excluded {
            batch::exec(
                "INSERT OR IGNORE INTO discover_taste_exclusions (subject_key, work_id, created_at) \
                 VALUES (?, ?, ?)",
                vec![
                    batch::text(&key),
                    batch::text(work_id.as_str()),
                    batch::text(&now),
                ],
            )
        } else {
            batch::exec(
                "DELETE FROM discover_taste_exclusions WHERE subject_key = ? AND work_id = ?",
                vec![batch::text(&key), batch::text(work_id.as_str())],
            )
        };
        let mut statements = vec![change];
        statements.extend(touch_settings(&key, &now));
        statements.extend(subject_change(
            subject,
            PersonKind::Exclusion,
            work_id.as_str(),
            &now,
        ));
        let operation_id = format!("taste-exclusion-{}", uuid::Uuid::new_v4());
        self.execute_host_batch(batch::request(&operation_id, statements))
            .await?;
        Ok(true)
    }

    /// Sets whether the library's shelves may stand in for `subject`'s
    /// taste.
    ///
    /// # Returns
    ///
    /// Whether anything changed.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn set_taste_library_prior(
        &self,
        subject: &DiscoverSubject,
        prior: LibraryPrior,
    ) -> Result<bool> {
        let key = subject.key();
        let current = discover_taste_settings::Entity::find_by_id(key.clone())
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .map_or(LibraryPrior::On, |row| {
                LibraryPrior::parse(&row.library_prior)
            });
        if current == prior {
            return Ok(false);
        }
        let now = now_str();
        let operation_id = format!("taste-library-prior-{}", uuid::Uuid::new_v4());
        let mut statements = vec![
            batch::exec(
                "UPDATE discover_taste_settings SET library_prior = ?, changed_at = ? \
                 WHERE subject_key = ?",
                vec![
                    batch::text(prior.as_str()),
                    batch::text(&now),
                    batch::text(&key),
                ],
            ),
            batch::exec(
                "INSERT OR IGNORE INTO discover_taste_settings \
                 (subject_key, library_prior, changed_at) VALUES (?, ?, ?)",
                vec![
                    batch::text(&key),
                    batch::text(prior.as_str()),
                    batch::text(&now),
                ],
            ),
        ];
        statements.extend(super::taste_inputs::taste_input_bump(
            super::taste_inputs::TasteInputKey::Subject(&key),
        ));
        self.execute_host_batch(batch::request(&operation_id, statements))
            .await?;
        Ok(true)
    }

    /// Forgets everything `subject` has said about their taste: names,
    /// weights, works left out and the library setting.
    ///
    /// # Returns
    ///
    /// Whether the taste is built differently now (works were left out or
    /// the library setting was off), so it should be built again.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn reset_taste_choices(&self, subject: &DiscoverSubject) -> Result<bool> {
        let before = self.taste_choices(subject).await?;
        let rebuild = !before.excluded.is_empty() || before.library_prior == LibraryPrior::Off;
        // Each work no longer left out follows the person as taken back:
        // the works are deleted a few dozen at a time, each batch with
        // their change markers, so a stop part way leaves no deletion
        // without its marker and a reset run again finishes the rest.
        let key = subject.key();
        let now = now_str();
        let works: Vec<&String> = before.excluded.iter().collect();
        for chunk in works.chunks(20) {
            let marks = vec!["?"; chunk.len()].join(", ");
            let mut params = vec![batch::text(&key)];
            params.extend(chunk.iter().map(|work| batch::text(work)));
            let mut statements = vec![batch::exec(
                &format!(
                    "DELETE FROM discover_taste_exclusions \
                     WHERE subject_key = ? AND work_id IN ({marks})"
                ),
                params,
            )];
            statements.extend(
                chunk
                    .iter()
                    .flat_map(|work| subject_change(subject, PersonKind::Exclusion, work, &now)),
            );
            // Each chunk moves the subject's counter with it, so a reset
            // cut short still marks every taste built before it stale.
            statements.extend(super::taste_inputs::taste_input_bump(
                super::taste_inputs::TasteInputKey::Subject(&key),
            ));
            let operation_id = format!("taste-exclusions-reset-{}", uuid::Uuid::new_v4());
            self.execute_host_batch(batch::request(&operation_id, statements))
                .await?;
        }
        // A work left out since the read above is newer than the reset
        // (one that came over a link has no marker here to carry its
        // deletion), so it stays; the rest of the choices go.
        self.forget_choices(&key, false).await?;
        if rebuild {
            let statements = touch_settings(&subject.key(), &now_str());
            let operation_id = format!("taste-choices-reset-{}", uuid::Uuid::new_v4());
            self.execute_host_batch(batch::request(&operation_id, statements))
                .await?;
        }
        Ok(rebuild)
    }

    /// Deletes every taste choice of `subject_key`, for a reset or a
    /// patron who is gone.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub(crate) async fn forget_taste_choices(&self, subject_key: &str) -> Result<()> {
        self.forget_choices(subject_key, true).await
    }

    /// Deletes `subject_key`'s axis choices and settings, and its
    /// exclusions too when `exclusions` is set.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    async fn forget_choices(&self, subject_key: &str, exclusions: bool) -> Result<()> {
        let statements = [
            Some("DELETE FROM discover_taste_axis_choices WHERE subject_key = ?"),
            exclusions.then_some("DELETE FROM discover_taste_exclusions WHERE subject_key = ?"),
            Some("DELETE FROM discover_taste_settings WHERE subject_key = ?"),
        ]
        .into_iter()
        .flatten()
        .map(|sql| batch::exec(sql, vec![batch::text(subject_key)]))
        .chain(super::taste_inputs::taste_input_bump(
            super::taste_inputs::TasteInputKey::Subject(subject_key),
        ))
        .collect();
        let operation_id = format!("taste-choices-forget-{}", uuid::Uuid::new_v4());
        self.execute_host_batch(batch::request(&operation_id, statements))
            .await?;
        Ok(())
    }
}

/// The writes for a work a person left out of their taste (or took back)
/// over a link, without the change marker a local write adds.
///
/// # Returns
///
/// The statements, and the SQL condition (with its parameters) that holds
/// once the write landed: leaving out a work past
/// [`MAX_TASTE_EXCLUSIONS`] writes nothing.
pub(crate) fn imported_exclusion(
    subject_key: &str,
    work_id: &TasteWorkId,
    excluded: bool,
    now: &str,
) -> (
    Vec<bookclerk_plugin_abi::TypedDbStatement>,
    (String, Vec<bookclerk_plugin_abi::DbValue>),
) {
    let change = if excluded {
        batch::exec(
            "INSERT OR IGNORE INTO discover_taste_exclusions (subject_key, work_id, created_at) \
             SELECT ?, ?, ? WHERE \
             (SELECT COUNT(*) FROM discover_taste_exclusions WHERE subject_key = ?) < ?",
            vec![
                batch::text(subject_key),
                batch::text(work_id.as_str()),
                batch::text(now),
                batch::text(subject_key),
                batch::int(i64::try_from(MAX_TASTE_EXCLUSIONS).unwrap_or(i64::MAX)),
            ],
        )
    } else {
        batch::exec(
            "DELETE FROM discover_taste_exclusions WHERE subject_key = ? AND work_id = ?",
            vec![batch::text(subject_key), batch::text(work_id.as_str())],
        )
    };
    let mut statements = vec![change];
    statements.extend(touch_settings(subject_key, now));
    let landed = if excluded {
        (
            "EXISTS (SELECT 1 FROM discover_taste_exclusions WHERE subject_key = ? AND work_id = ?)"
                .to_string(),
            vec![batch::text(subject_key), batch::text(work_id.as_str())],
        )
    } else {
        ("1 = 1".to_string(), Vec::new())
    };
    (statements, landed)
}
