//! What a book's own files said against what the acquire expected
//! (`docs/adr/audio-streams.md`, decision 5), and the review flag a
//! mismatch raises.
//!
//! The checks themselves run in the acquire
//! (`bookclerk_acquire::file_evidence`); this module keeps one verdict per
//! edition and checked source. A mismatch flags the edition for an
//! Administrator's review until they mark it reviewed. A later check of
//! the same source that finds something else clears the mark, so a new
//! problem is never hidden behind an old review; one that finds the same
//! keeps it.

use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, QueryOrder, QuerySelect};

use super::{now_str, LibraryStore};
use crate::entities::edition_evidence_checks;
use crate::error::{LibraryError, Result};
use crate::store_support::batch;

/// Most rows one review page returns.
pub const MAX_REVIEW_PAGE: u64 = 200;

/// Longest source id a check is kept under, in bytes.
pub const MAX_EVIDENCE_SOURCE_ID_BYTES: usize = 128;

/// What the checks found, taken together.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EvidenceVerdict {
    /// At least one check could compare, and none disagreed.
    Consistent,
    /// No check had enough to compare.
    Inconclusive,
    /// At least one check disagreed.
    Mismatch,
}

impl EvidenceVerdict {
    /// Every verdict, in the order the stored values are documented.
    pub const ALL: [Self; 3] = [Self::Consistent, Self::Inconclusive, Self::Mismatch];

    /// The stored spelling.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Consistent => "consistent",
            Self::Inconclusive => "inconclusive",
            Self::Mismatch => "mismatch",
        }
    }

    /// Reads a stored spelling.
    #[must_use]
    pub fn parse(stored: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|verdict| verdict.as_str() == stored)
    }
}

/// One way a book's files disagreed with what was expected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum MismatchReason {
    /// The running time is far from every expected one.
    Runtime,
    /// The chapter starts and counts match no expected list.
    ChapterLayout,
    /// The chapter titles match no expected list.
    ChapterTitles,
    /// No stream is in the edition's language.
    Language,
    /// The embedded cover shows another picture than the listing's.
    Cover,
}

impl MismatchReason {
    /// Every reason, in the order they are stored and shown.
    pub const ALL: [Self; 5] = [
        Self::Runtime,
        Self::ChapterLayout,
        Self::ChapterTitles,
        Self::Language,
        Self::Cover,
    ];

    /// The stored spelling.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Runtime => "runtime",
            Self::ChapterLayout => "chapter_layout",
            Self::ChapterTitles => "chapter_titles",
            Self::Language => "language",
            Self::Cover => "cover",
        }
    }

    /// Reads a stored spelling.
    #[must_use]
    pub fn parse(stored: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|reason| reason.as_str() == stored)
    }
}

/// Which files were checked.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum EvidenceSource {
    /// The files a store delivered for one acquire, named by the store
    /// and the product.
    Delivery(String),
    /// The files of one upload batch, named by the batch.
    Upload(String),
}

impl EvidenceSource {
    /// The stored `(source_kind, source_id)`.
    #[must_use]
    pub fn key(&self) -> (&'static str, &str) {
        match self {
            Self::Delivery(id) => ("delivery", id),
            Self::Upload(id) => ("upload", id),
        }
    }

    /// Reads a stored pair.
    #[must_use]
    pub fn parse(kind: &str, id: &str) -> Option<Self> {
        match kind {
            "delivery" => Some(Self::Delivery(id.to_owned())),
            "upload" => Some(Self::Upload(id.to_owned())),
            _ => None,
        }
    }
}

/// One stored check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EvidenceCheck {
    /// The edition (`editions.id`).
    pub edition_id: String,
    /// What was checked.
    pub source: EvidenceSource,
    /// What the checks found.
    pub verdict: EvidenceVerdict,
    /// Every check that disagreed, in [`MismatchReason::ALL`] order.
    pub reasons: Vec<MismatchReason>,
    /// RFC 3339 time of the check.
    pub checked_at: String,
    /// RFC 3339 time an Administrator marked a mismatch reviewed.
    pub reviewed_at: Option<String>,
}

impl EvidenceCheck {
    /// Whether this check flags its edition for review: a mismatch nobody
    /// has marked reviewed.
    #[must_use]
    pub fn needs_review(&self) -> bool {
        self.verdict == EvidenceVerdict::Mismatch && self.reviewed_at.is_none()
    }
}

/// What the library knows about an edition that a book's files can be
/// checked against.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EditionExpectation {
    /// The edition's running time, in milliseconds (whole minutes).
    pub runtime_ms: Option<u64>,
    /// Its expression's language, as stored.
    pub language: Option<String>,
    /// Its cover's address, when it has one.
    pub cover_url: Option<String>,
}

/// `reasons` in stored form: sorted, once each, comma-separated.
fn stored_reasons(reasons: &[MismatchReason]) -> String {
    let mut sorted = reasons.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    sorted
        .iter()
        .map(|reason| reason.as_str())
        .collect::<Vec<_>>()
        .join(",")
}

/// A stored row; `None` for values this build cannot read.
fn check_of(row: edition_evidence_checks::Model) -> Option<EvidenceCheck> {
    let reasons = if row.reasons.is_empty() {
        Vec::new()
    } else {
        row.reasons
            .split(',')
            .map(MismatchReason::parse)
            .collect::<Option<Vec<_>>>()?
    };
    Some(EvidenceCheck {
        source: EvidenceSource::parse(&row.source_kind, &row.source_id)?,
        verdict: EvidenceVerdict::parse(&row.verdict)?,
        edition_id: row.edition_id,
        reasons,
        checked_at: row.checked_at,
        reviewed_at: row.reviewed_at,
    })
}

impl LibraryStore {
    /// Records what the checks of one source found for an edition,
    /// replacing that source's earlier check.
    ///
    /// An earlier review mark stays only when the verdict and reasons are
    /// the same as before.
    ///
    /// # Arguments
    ///
    /// * `edition_id` - The edition (`editions.id`).
    /// * `source` - The files checked.
    /// * `verdict` - What the checks found.
    /// * `reasons` - The checks that disagreed; ignored unless `verdict`
    ///   is [`EvidenceVerdict::Mismatch`].
    ///
    /// # Errors
    ///
    /// [`LibraryError::Invalid`] for an empty source id or one over
    /// [`MAX_EVIDENCE_SOURCE_ID_BYTES`], [`LibraryError::NotFound`] for an
    /// unknown edition, otherwise the database error.
    pub async fn record_evidence_check(
        &self,
        edition_id: &str,
        source: &EvidenceSource,
        verdict: EvidenceVerdict,
        reasons: &[MismatchReason],
    ) -> Result<()> {
        let (kind, id) = source.key();
        if id.is_empty() || id.len() > MAX_EVIDENCE_SOURCE_ID_BYTES {
            return Err(LibraryError::Invalid(
                "an evidence source id must be 1 to 128 bytes".into(),
            ));
        }
        self.require_edition(edition_id).await?;
        let reasons = match verdict {
            EvidenceVerdict::Mismatch => stored_reasons(reasons),
            EvidenceVerdict::Consistent | EvidenceVerdict::Inconclusive => String::new(),
        };
        let now = now_str();
        let statements = vec![
            // Canonical SQL-v1 has no `ON CONFLICT … DO UPDATE`: the row is
            // updated in place, then the insert adds it when it is new.
            batch::exec(
                "UPDATE edition_evidence_checks SET \
                 reviewed_at = CASE WHEN verdict = ? AND reasons = ? THEN reviewed_at ELSE NULL END, \
                 reviewed_by_user_id = CASE WHEN verdict = ? AND reasons = ? \
                   THEN reviewed_by_user_id ELSE NULL END, \
                 verdict = ?, reasons = ?, checked_at = ? \
                 WHERE edition_id = ? AND source_kind = ? AND source_id = ?",
                vec![
                    batch::text(verdict.as_str()),
                    batch::text(&reasons),
                    batch::text(verdict.as_str()),
                    batch::text(&reasons),
                    batch::text(verdict.as_str()),
                    batch::text(&reasons),
                    batch::text(&now),
                    batch::text(edition_id),
                    batch::text(kind),
                    batch::text(id),
                ],
            ),
            batch::exec(
                "INSERT OR IGNORE INTO edition_evidence_checks \
                 (edition_id, source_kind, source_id, verdict, reasons, checked_at) \
                 VALUES (?, ?, ?, ?, ?, ?)",
                vec![
                    batch::text(edition_id),
                    batch::text(kind),
                    batch::text(id),
                    batch::text(verdict.as_str()),
                    batch::text(&reasons),
                    batch::text(&now),
                ],
            ),
        ];
        self.execute_host_batch(batch::request(
            &format!("evidence-check-{edition_id}-{}", uuid::Uuid::new_v4()),
            statements,
        ))
        .await?;
        Ok(())
    }

    /// Every stored check of an edition, oldest source first.
    ///
    /// # Errors
    ///
    /// Returns the read error.
    pub async fn evidence_checks(&self, edition_id: &str) -> Result<Vec<EvidenceCheck>> {
        Ok(edition_evidence_checks::Entity::find()
            .filter(edition_evidence_checks::Column::EditionId.eq(edition_id))
            .order_by_asc(edition_evidence_checks::Column::CheckedAt)
            .order_by_asc(edition_evidence_checks::Column::SourceKind)
            .order_by_asc(edition_evidence_checks::Column::SourceId)
            .all(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .into_iter()
            .filter_map(check_of)
            .collect())
    }

    /// Checks that flag their edition for review, newest first.
    ///
    /// # Arguments
    ///
    /// * `limit` - Most rows to return; at most [`MAX_REVIEW_PAGE`].
    ///
    /// # Errors
    ///
    /// Returns the read error.
    pub async fn evidence_checks_needing_review(&self, limit: u64) -> Result<Vec<EvidenceCheck>> {
        Ok(edition_evidence_checks::Entity::find()
            .filter(edition_evidence_checks::Column::Verdict.eq(EvidenceVerdict::Mismatch.as_str()))
            .filter(edition_evidence_checks::Column::ReviewedAt.is_null())
            .order_by_desc(edition_evidence_checks::Column::CheckedAt)
            .order_by_asc(edition_evidence_checks::Column::EditionId)
            .limit(limit.min(MAX_REVIEW_PAGE))
            .all(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .into_iter()
            .filter_map(check_of)
            .collect())
    }

    /// Marks every mismatch of an edition reviewed, which clears its
    /// review flag until a check finds something new.
    ///
    /// # Arguments
    ///
    /// * `edition_id` - The edition (`editions.id`).
    /// * `user_id` - The Administrator (`users.id`); `None` for the
    ///   operator.
    ///
    /// # Returns
    ///
    /// How many checks were marked.
    ///
    /// # Errors
    ///
    /// Returns the database error.
    pub async fn mark_evidence_reviewed(
        &self,
        edition_id: &str,
        user_id: Option<i64>,
    ) -> Result<u64> {
        let now = now_str();
        let reply = self
            .execute_host_batch(batch::request(
            &format!("evidence-reviewed-{edition_id}-{}", uuid::Uuid::new_v4()),
            vec![batch::exec(
                "UPDATE edition_evidence_checks SET reviewed_at = ?, reviewed_by_user_id = ? \
                 WHERE edition_id = ? AND verdict = 'mismatch' AND reviewed_at IS NULL",
                vec![
                    batch::text(&now),
                    batch::int_opt(user_id),
                    batch::text(edition_id),
                ],
            )],
        ))
        .await?;
        Ok(batch::rows_affected(&reply, 0))
    }

    /// Records the cover embedded in an edition's files as that source's
    /// cover claim (`metadata_claims`, field `cover`, source `file`),
    /// replacing its earlier one.
    ///
    /// The claim names the image by its SHA-256; its fingerprint is in
    /// `cover_fingerprints`. It ranks below a store listing's and a
    /// provider's cover (`docs/adr/cover-fingerprints.md`).
    ///
    /// # Arguments
    ///
    /// * `edition_id` - The edition (`editions.id`).
    /// * `source_id` - The files' source: a delivery or an upload batch.
    /// * `image_sha256` - Lowercase hex SHA-256 of the embedded picture.
    ///
    /// # Errors
    ///
    /// [`LibraryError::Invalid`] for a digest that is not lowercase hex
    /// SHA-256 or a source id that is empty or over
    /// [`MAX_EVIDENCE_SOURCE_ID_BYTES`], [`LibraryError::NotFound`] for an
    /// unknown edition, otherwise the database error.
    pub async fn record_embedded_cover(
        &self,
        edition_id: &str,
        source_id: &str,
        image_sha256: &str,
    ) -> Result<()> {
        let hex = image_sha256.len() == 64
            && image_sha256
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte));
        if !hex || source_id.is_empty() || source_id.len() > MAX_EVIDENCE_SOURCE_ID_BYTES {
            return Err(LibraryError::Invalid(
                "an embedded cover needs a SHA-256 and a source id of 1 to 128 bytes".into(),
            ));
        }
        self.require_edition(edition_id).await?;
        let now = now_str();
        let next = "(SELECT COALESCE(MAX(revision), 0) + 1 FROM metadata_claims \
                    WHERE subject_kind = 'edition' AND subject_id = ? AND field = 'cover')";
        let statements = vec![
            batch::exec(
                &format!(
                    "UPDATE metadata_claims SET value_digest = ?, updated_at = ?, revision = {next} \
                     WHERE subject_kind = 'edition' AND subject_id = ? AND field = 'cover' \
                     AND source_kind = 'file' AND source_id = ? AND locale = '' \
                     AND value_digest <> ?"
                ),
                vec![
                    batch::text(image_sha256),
                    batch::text(&now),
                    batch::text(edition_id),
                    batch::text(edition_id),
                    batch::text(source_id),
                    batch::text(image_sha256),
                ],
            ),
            batch::exec(
                &format!(
                    "INSERT OR IGNORE INTO metadata_claims (subject_kind, subject_id, field, \
                     source_kind, source_id, locale, value_digest, revision, updated_at) \
                     SELECT 'edition', ?, 'cover', 'file', ?, '', ?, {next}, ?"
                ),
                vec![
                    batch::text(edition_id),
                    batch::text(source_id),
                    batch::text(image_sha256),
                    batch::text(edition_id),
                    batch::text(&now),
                ],
            ),
        ];
        self.execute_host_batch(batch::request(
            &format!("cover-claim-{edition_id}-{}", uuid::Uuid::new_v4()),
            statements,
        ))
        .await?;
        Ok(())
    }

    /// The covers an edition's files carry, as `(source_id, image_sha256)`
    /// pairs, newest claim first.
    ///
    /// # Errors
    ///
    /// Returns the read error.
    pub async fn embedded_covers(&self, edition_id: &str) -> Result<Vec<(String, String)>> {
        use crate::entities::metadata_claims;
        Ok(metadata_claims::Entity::find()
            .filter(metadata_claims::Column::SubjectKind.eq("edition"))
            .filter(metadata_claims::Column::SubjectId.eq(edition_id))
            .filter(metadata_claims::Column::Field.eq("cover"))
            .filter(metadata_claims::Column::SourceKind.eq("file"))
            .order_by_desc(metadata_claims::Column::Revision)
            .limit(MAX_REVIEW_PAGE)
            .all(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .into_iter()
            .map(|row| (row.source_id, row.value_digest))
            .collect())
    }

    /// What the library knows about an edition that its files can be
    /// checked against: its running time, language and cover address.
    ///
    /// # Returns
    ///
    /// `None` for an unknown edition.
    ///
    /// # Errors
    ///
    /// Returns the read error.
    pub async fn edition_expectation(&self, edition_id: &str) -> Result<Option<EditionExpectation>> {
        use crate::entities::{editions, expressions};
        let Some(edition) = editions::Entity::find_by_id(edition_id.to_owned())
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
        else {
            return Ok(None);
        };
        let language = expressions::Entity::find_by_id(edition.expression_id.clone())
            .one(&self.db)
            .await
            .map_err(LibraryError::Orm)?
            .and_then(|expression| expression.language);
        Ok(Some(EditionExpectation {
            runtime_ms: edition
                .duration_minutes
                .and_then(|minutes| u64::try_from(minutes).ok())
                .filter(|minutes| *minutes > 0)
                .map(|minutes| minutes.saturating_mul(60_000)),
            language,
            cover_url: edition.cover_url.filter(|url| !url.trim().is_empty()),
        }))
    }
}
