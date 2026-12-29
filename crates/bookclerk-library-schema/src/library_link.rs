//! Named-atomic parameters for writing a resolved listing.
//!
//! [`bookclerk_resolve::resolve`] decides what a listing links to; these
//! types carry its plan to the database as host-compiled SQL batches
//! ([`crate::DbAtomicParams::LinkListing`] and
//! [`crate::DbAtomicParams::WriteCredits`]). The link is one atomic batch,
//! never a read-modify-write across statements, so it needs no interactive
//! transaction: every insert is guarded in its own `WHERE`
//! clause, and the batch answers `retry` when another writer got there
//! first, so the caller resolves again against the new rows.

use serde::{Deserialize, Serialize};

/// A new `works` row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkWorkRow {
    /// Work id.
    pub id: String,
    /// Stored work kind (`book`, …).
    pub kind: String,
    /// Display title.
    pub title: String,
    /// The work matcher's key; empty when never matched by text.
    pub match_key: String,
    /// Parent show, for a podcast episode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_work_id: Option<String>,
}

/// A new `expressions` row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkExpressionRow {
    /// Expression id.
    pub id: String,
    /// The work it realises.
    pub work_id: String,
    /// Stored expression kind.
    pub kind: String,
    /// Lower-cased language code when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    /// Stored abridgement.
    pub abridgement: String,
    /// Sorted, cleaned performer names.
    pub credit_key: String,
}

/// A new `editions` row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkEditionRow {
    /// Edition id.
    pub id: String,
    /// The expression it releases.
    pub expression_id: String,
    /// Stored media kind.
    pub media_kind: String,
    /// Display title.
    pub title: String,
    /// Subtitle.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
    /// Publication date (RFC 3339).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub published_at: Option<String>,
    /// Runtime in whole minutes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_minutes: Option<i64>,
}

/// The show a stored, show-less episode work gains.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkWorkParent {
    /// The episode work.
    pub work_id: String,
    /// The show work.
    pub parent_work_id: String,
}

/// The matcher key a stored work without one gains.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkWorkMatchKey {
    /// The work, whose stored key is empty.
    pub work_id: String,
    /// Its stored kind; only works of this kind compete for the key.
    pub kind: String,
    /// Its show, for an episode; episodes only compete within one show.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_work_id: Option<String>,
    /// The key it gains.
    pub match_key: String,
}

/// Fields a listing fills on a stored edition that lacks them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkEditionFill {
    /// Subtitle.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
    /// Publication date (RFC 3339).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub published_at: Option<String>,
    /// Runtime in whole minutes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_minutes: Option<i64>,
}

/// Fields a listing fills on a stored expression that lacks them.
///
/// Each value is written only where the stored one is unknown: a NULL
/// language, an `unknown` abridgement or an empty performer key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkExpressionFill {
    /// The stored expression to fill.
    pub expression_id: String,
    /// Stored expression kind; a row of another kind is left alone.
    pub kind: String,
    /// BCP 47 language tag.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    /// Stored abridgement (`unknown` fills nothing).
    pub abridgement: String,
    /// Normalised performer credit key (empty fills nothing).
    pub credit_key: String,
}

/// An `edition_identifiers` row to attach.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkIdentifierRow {
    /// Stored scheme.
    pub scheme: String,
    /// Normalised value.
    pub value: String,
    /// Lower-cased marketplace for a scoped scheme; empty otherwise.
    pub marketplace: String,
    /// `strong` or `weak`.
    pub strength: String,
    /// Unique key of a strong identifier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub strong_key: Option<String>,
}

/// A `work_identifiers` row to attach.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkWorkIdentifierRow {
    /// Stored scheme.
    pub scheme: String,
    /// Normalised value.
    pub value: String,
}

/// A `resolution_conflicts` row to record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkConflictRow {
    /// Stored conflict kind (`strong_identifiers`, …).
    pub kind: String,
    /// JSON array of the edition or work ids involved.
    pub subject_ids: String,
}

/// A `core.events` row the link publishes when it commits.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkEvent {
    /// Event id (UUID).
    pub id: String,
    /// Event type (`edition_linked`, `edition_updated`, `holding_added`).
    pub event_type: String,
    /// Tenant account id; empty for library-wide events.
    pub account_id: String,
    /// PluginKey of the storefront that reported the listing.
    pub source: String,
    /// Unique with the event type; a replay never publishes twice.
    pub dedup_key: String,
    /// Bounded JSON payload.
    pub payload: String,
    /// FIFO key copied onto deliveries.
    pub ordering_key: String,
}

/// The library's word for a stored work only outside word had made
/// (`bookclerk_resolve::WorkConfirmation`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkWorkConfirmation {
    /// The work.
    pub work_id: String,
    /// Its title from now on.
    pub title: String,
    /// The matcher key it must have for the confirmation to apply.
    pub match_key: String,
    /// The show it must belong to, or `None` when it must have none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_work_id: Option<String>,
    /// The identifiers of outside word the plan accounted for on the work's
    /// editions. Any other one there was added since, so the confirmation
    /// does not apply.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub edition_identifiers: Vec<LinkIdentifierRow>,
    /// As `edition_identifiers`, on the work itself.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub work_identifiers: Vec<LinkWorkIdentifierRow>,
    /// The listing's edition, as the listing describes it.
    pub edition: LinkEditionRow,
    /// That edition's expression, as the listing describes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expression: Option<LinkExpressionRow>,
}

/// Everything one listing's link writes, as one atomic batch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListingLinkParams {
    /// True when the listing is outside word (a patron, their branch,
    /// another library): what the batch makes is not vouched for, and rows
    /// the library vouches for keep what they say.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub outside: bool,
    /// True when the batch drops what outside word said about the stored
    /// listing, because the library now reports it itself.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub listing_confirmed: bool,
    /// The stored work the listing confirms.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work_confirmed: Option<LinkWorkConfirmation>,
    /// Strong keys taken off the doubtful editions outside word put them on.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub strong_keys_taken: Vec<String>,
    /// Work identifiers taken off doubtful works the same way.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub work_identifiers_taken: Vec<LinkWorkIdentifierRow>,
    /// Listing id (new or stored).
    pub listing_id: String,
    /// True when the batch inserts the listing.
    pub listing_is_new: bool,
    /// Storefront PluginKey.
    pub plugin_key: String,
    /// Lower-cased marketplace.
    pub marketplace: String,
    /// The store's product id.
    pub product_id: String,
    /// Title as the store lists it.
    pub title: String,
    /// Store category labels.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub categories: Option<String>,
    /// The edition the listing reaches.
    pub edition_id: String,
    /// The edition a stored listing sold when the plan was made; the
    /// refresh only applies while it still does, so a concurrent relink
    /// makes the batch answer `retry` instead of being overwritten.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stored_edition_id: Option<String>,
    /// Strong keys that must still be unowned for a new edition to be
    /// created; another writer taking one makes the batch answer `retry`.
    #[serde(default)]
    pub gate_strong_keys: Vec<String>,
    /// A new work.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new_work: Option<LinkWorkRow>,
    /// A new expression.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new_expression: Option<LinkExpressionRow>,
    /// A new edition.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new_edition: Option<LinkEditionRow>,
    /// Fields to fill on a stored edition.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edition_fill: Option<LinkEditionFill>,
    /// The stored edition as the library's first listing of it describes it,
    /// in place of what outside word alone had said. Applies only while no
    /// listing the library vouches for sells the edition.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edition_retold: Option<LinkEditionRow>,
    /// Fields to fill on the stored edition's expression.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expression_fill: Option<LinkExpressionFill>,
    /// As `edition_retold`, for that edition's expression: applies only
    /// while no such listing sells any of its editions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expression_retold: Option<LinkExpressionRow>,
    /// A show link for a stored episode work that has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work_parent: Option<LinkWorkParent>,
    /// Works with the new work's matcher key that the snapshot already
    /// held; any other same-key work stored since holds the new work back.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub known_rivals: Vec<String>,
    /// A matcher key for a stored work that has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work_match_key: Option<LinkWorkMatchKey>,
    /// Edition identifiers to attach.
    #[serde(default)]
    pub edition_identifiers: Vec<LinkIdentifierRow>,
    /// The work work identifiers attach to.
    #[serde(default)]
    pub work_id: String,
    /// Work identifiers to attach.
    #[serde(default)]
    pub work_identifiers: Vec<LinkWorkIdentifierRow>,
    /// The holding to insert or refresh; `None` for a catalog listing
    /// nobody in the library holds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub holding: Option<LinkHoldingRow>,
    /// Conflicts to record.
    #[serde(default)]
    pub conflicts: Vec<LinkConflictRow>,
    /// Events to publish.
    #[serde(default)]
    pub events: Vec<LinkEvent>,
    /// When set, the batch marks the listing's work for a taste row
    /// refresh at this time (RFC 3339, microseconds, UTC) once the listing
    /// sells the planned edition and somebody holds the work: the write
    /// announces no library event, so its caller refreshes the row next,
    /// and the mark has the heartbeat do it when that refresh fails.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub taste_mark: Option<String>,
}

/// A `holdings` row a link batch inserts or refreshes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkHoldingRow {
    /// Stored holder (`account:<id>` of an account of the listing's plugin,
    /// or `node:<id>`); the typed holder columns are derived from it.
    pub holder: String,
    /// Id a new holding is inserted with; the `holding_added` event names
    /// it, so a later holding of the same listing announces itself again.
    #[serde(default)]
    pub holding_id: String,
    /// Stored entitlement.
    pub entitlement: String,
    /// Access a store scan reported (`available` or `ended`). `None` when
    /// the write does not know it (any writer but a scan, or a batch
    /// written before the field existed): a new holding is then available
    /// and a stored one keeps its access and its entitlement.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access: Option<String>,
    /// When the holder bought or added it (RFC 3339).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub purchased_at: Option<String>,
}

/// A store's own id for a series or contributor, keyed as
/// `series_identifiers` and `contributor_identifiers` key it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EntityStoreIdRow {
    /// The store's plugin key.
    pub scheme: String,
    /// Lower-cased marketplace the id was reported in.
    pub marketplace: String,
    /// The id, trimmed.
    pub value: String,
}

/// A contributor one listing credits, and how its row is found.
///
/// The row the credits use is, in order: the contributor `store_id`
/// already names; the contributor of a credit on `work_id` (or any of its
/// expressions or editions) with the same `name_key`; or a new row with
/// `id`. A name alone never joins two works (see
/// `docs/adr/entity-identity.md`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContributorRow {
    /// Id of the row made when no stored contributor is found: derived from
    /// the store id when there is one, else from the cleaned name and work.
    pub id: String,
    /// Display name.
    pub name: String,
    /// Name for sorting.
    pub sort_name: String,
    /// Cleaned name; the shared-work join compares it.
    pub name_key: String,
    /// The work the listing's credits are on.
    #[serde(default)]
    pub work_id: String,
    /// The store's own id for the contributor, when it reported one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub store_id: Option<EntityStoreIdRow>,
    /// When set, the batch merges the contributor the shared work names
    /// into the one the store id names, if the two differ, under this
    /// `entity_merges` id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merge_id: Option<String>,
    /// When true, the batch attaches `store_id` to the contributor found
    /// by the shared work (or the row made for the listing).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub attach: bool,
    /// When true, the shared-work join only finds a contributor credited
    /// on the work as an author, so an id a catalog gives an author never
    /// lands on a narrator of the same name.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub authors_only: bool,
}

/// A `credits` row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreditRow {
    /// `work`, `expression` or `edition`.
    pub target_kind: String,
    /// Target id.
    pub target_id: String,
    /// Contributor id.
    pub contributor_id: String,
    /// Stored role.
    pub role: String,
    /// Billing position.
    pub position: i64,
}

/// A series one listing names, and how its row is found: as for
/// [`ContributorRow`], by store id, then by an entry of `work_id` with the
/// same `name_key`, else a new row with `id`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SeriesRow {
    /// Id of the row made when no stored series is found: derived from the
    /// store id when there is one, else from the cleaned name and work.
    pub id: String,
    /// Display name.
    pub name: String,
    /// Cleaned name; the shared-work join compares it.
    pub name_key: String,
    /// The work the listing places in the series.
    #[serde(default)]
    pub work_id: String,
    /// The store's own id for the series, when it reported one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub store_id: Option<EntityStoreIdRow>,
    /// As [`ContributorRow::merge_id`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merge_id: Option<String>,
    /// As [`ContributorRow::attach`].
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub attach: bool,
}

/// A `series_entries` row.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SeriesEntryRow {
    /// Series id.
    pub series_id: String,
    /// Work id.
    pub work_id: String,
    /// The language whose recordings are in the series; `""` for any.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub language: String,
    /// Position label.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<String>,
    /// Sortable position.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sort_position: Option<f64>,
}

/// Statements a merge of two series or contributors takes: the merge
/// record, moving the loser's credits or entries (two), its store ids and
/// earlier merges, and deleting the loser.
pub const MERGE_STATEMENTS: usize = 6;

/// One batch of idempotent credit and series inserts.
///
/// Contributors and series precede the rows that reference them, in this
/// batch or an earlier one.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreditBatchParams {
    /// Set for outside word: the credits and series entries are written, and
    /// store ids attached and merged by, only while the library does not
    /// vouch for this work.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unless_vouched: Option<String>,
    /// Contributors to insert when missing.
    #[serde(default)]
    pub contributors: Vec<ContributorRow>,
    /// Credits to insert when missing.
    #[serde(default)]
    pub credits: Vec<CreditRow>,
    /// Series to insert when missing.
    #[serde(default)]
    pub series: Vec<SeriesRow>,
    /// Series entries to insert when missing.
    #[serde(default)]
    pub series_entries: Vec<SeriesEntryRow>,
    /// Events to publish once the rows above are written: the last batch
    /// of a link carries one `edition_updated` for the listing's edition,
    /// so consumers that derive from credits and series (the library page
    /// index, the works search index) refresh after them. Each is
    /// published only while some listing of any edition of its edition's
    /// work is held.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub events: Vec<LinkEvent>,
}

impl CreditBatchParams {
    /// The number of statements the batch compiles to.
    #[must_use]
    pub fn statement_count(&self) -> usize {
        let identity = |merge: bool, made: bool, attach: bool| {
            (if merge { MERGE_STATEMENTS } else { 0 }) + usize::from(made) + usize::from(attach)
        };
        self.contributors
            .iter()
            .map(|c| {
                identity(
                    c.merge_id.is_some(),
                    self.credits.iter().any(|cr| cr.contributor_id == c.id),
                    c.attach && c.store_id.is_some(),
                )
            })
            .sum::<usize>()
            + self
                .series
                .iter()
                .map(|s| {
                    identity(
                        s.merge_id.is_some(),
                        self.series_entries.iter().any(|e| e.series_id == s.id),
                        s.attach && s.store_id.is_some(),
                    )
                })
                .sum::<usize>()
            + self.credits.len()
            + self.series_entries.len()
            + self.events.len()
    }
}

#[cfg(test)]
mod tests {
    use super::LinkHoldingRow;

    /// A holding row without access (written before access existed, or by
    /// a writer that does not know it) reports none; one with access keeps
    /// it.
    #[test]
    fn a_holding_row_without_access_reports_none() {
        let old: LinkHoldingRow =
            serde_json::from_str(r#"{"holder":"account:a1","entitlement":"purchase"}"#).unwrap();
        assert_eq!(old.access, None);
        assert!(!serde_json::to_string(&old).unwrap().contains("access"));
        let ended: LinkHoldingRow = serde_json::from_str(
            r#"{"holder":"account:a1","entitlement":"plus","access":"ended"}"#,
        )
        .unwrap();
        assert_eq!(ended.access.as_deref(), Some("ended"));
        let back: LinkHoldingRow =
            serde_json::from_str(&serde_json::to_string(&ended).unwrap()).unwrap();
        assert_eq!(back, ended);
    }
}
