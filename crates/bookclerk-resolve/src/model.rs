//! Stored rows the resolver reads, the snapshot of them it is given, and
//! the plan of writes it returns.

use crate::identifiers::IdentifierKey;
use crate::kinds::{
    Abridgement, Entitlement, ExpressionKind, HoldingAccess, Level, MediaKind, WorkKind,
};
use crate::listing::{Credit, Holder, ListingKey, Reporter, SeriesEntry};

/// A stored work (`works`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkRow {
    /// Work id.
    pub id: String,
    /// Kind of work.
    pub kind: WorkKind,
    /// Display title.
    pub title: String,
    /// The work matcher's key ([`crate::listing::work_match_key`]); empty
    /// when the work is never matched by text.
    pub match_key: String,
    /// The show a podcast episode belongs to.
    pub parent_work_id: Option<String>,
    /// True when the library's own word made or confirmed the work: its
    /// key, its show and every identifier on it.
    pub vouched: bool,
}

/// A stored expression (`expressions`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExpressionRow {
    /// Expression id.
    pub id: String,
    /// The work it realises.
    pub work_id: String,
    /// How it realises the work.
    pub kind: ExpressionKind,
    /// Lower-cased language code; `None` when unknown.
    pub language: Option<String>,
    /// Abridgement.
    pub abridgement: Abridgement,
    /// Sorted, cleaned names of its narrator, translator, host and cast
    /// credits ([`crate::listing::Listing::expression_credit_key`]).
    pub credit_key: String,
}

/// A stored edition (`editions`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditionRow {
    /// Edition id.
    pub id: String,
    /// The expression it releases.
    pub expression_id: String,
    /// Its form.
    pub media_kind: MediaKind,
    /// Display title.
    pub title: String,
    /// Subtitle.
    pub subtitle: Option<String>,
    /// Publication date (RFC 3339).
    pub published_at: Option<String>,
    /// Runtime in whole minutes.
    pub duration_minutes: Option<i64>,
}

/// An identifier attached to an edition (`edition_identifiers`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct EditionIdentifierRow {
    /// The edition.
    pub edition_id: String,
    /// The identifier.
    pub key: IdentifierKey,
}

/// An identifier attached to a work (`work_identifiers`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct WorkIdentifierRow {
    /// The work.
    pub work_id: String,
    /// The identifier.
    pub key: IdentifierKey,
}

/// A stored store listing (`store_listings`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListingRow {
    /// Listing id.
    pub id: String,
    /// Store, marketplace and product.
    pub key: ListingKey,
    /// The edition it sells.
    pub edition_id: String,
    /// True when the library's own word (or an Administrator's pin) says it
    /// sells that edition.
    pub vouched: bool,
}

/// A stored holding (`holdings`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HoldingRow {
    /// The listing held.
    pub listing_id: String,
    /// Who holds it.
    pub holder: Holder,
    /// How they hold it.
    pub entitlement: Entitlement,
    /// Whether they can download or play it now; in a plan, `None` when the
    /// write does not report it, so the stored value stays (a stored row
    /// always has one).
    pub access: Option<HoldingAccess>,
    /// When they bought or added it (RFC 3339).
    pub purchased_at: Option<String>,
}

/// An Administrator's decision the resolver obeys (`resolution_overrides`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Override {
    /// This listing sells that edition, whatever its identifiers say.
    PinListing {
        /// The listing.
        listing: ListingKey,
        /// The edition it sells.
        edition_id: String,
    },
    /// The work matcher never joins a new listing to this work (a split).
    IsolateWork {
        /// The work.
        work_id: String,
    },
}

/// The stored rows that bear on one listing, read before resolving it.
///
/// The caller fills it with:
///
/// - the listing's own row and its parent show's;
/// - every edition identifier row sharing one of the listing's edition
///   identifiers, and every identifier row of each edition included;
/// - every work identifier row sharing one of the listing's work identifiers;
/// - the editions those rows, the two listings and any pin reach, with
///   their expressions and works;
/// - every work with the listing's match key and work kind;
/// - every expression of each included work;
/// - the pins on the listing and the isolations of included works;
/// - the holder's holding of the listing;
/// - which included works, expressions and editions already have credits,
///   and the languages in which included works already have series entries;
/// - the identifiers outside word put on an included work the library does
///   not vouch for, on every one of its editions;
/// - which included editions and expressions only outside word describes, for
///   a listing the library reports for the first time.
///
/// [`Snapshot::is_closed`] checks the references are complete.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Snapshot {
    /// The listing's stored row, when it was seen before.
    pub listing: Option<ListingRow>,
    /// The parent show's stored listing, for an episode.
    pub parent_listing: Option<ListingRow>,
    /// Stored rows sharing one of the listing's edition identifiers.
    pub edition_identifiers: Vec<EditionIdentifierRow>,
    /// Stored rows sharing one of the listing's work identifiers.
    pub work_identifiers: Vec<WorkIdentifierRow>,
    /// Editions the rows above reach.
    pub editions: Vec<EditionRow>,
    /// Expressions of those editions and of every included work.
    pub expressions: Vec<ExpressionRow>,
    /// Works of those expressions, identifier rows and match candidates.
    pub works: Vec<WorkRow>,
    /// Overrides on the listing or on any included work.
    pub overrides: Vec<Override>,
    /// The holder's stored holding of the listing.
    pub holding: Option<HoldingRow>,
    /// Included works, expressions and editions whose credits are complete.
    ///
    /// A store that writes credits in several batches must commit each
    /// target's first-billed credit (position 0) last and count only
    /// targets that have it, so a partial write is finished on the next
    /// scan rather than taken as complete.
    pub credited: Vec<(Level, String)>,
    /// Each language in which an included work has a series entry, as
    /// `(work id, language)`; an entry of no known language is `""`.
    pub series_languages: Vec<(String, String)>,
    /// Included works that are another work's parent: shows with episodes.
    ///
    /// Read only for an episode listing, which never moves such a work under
    /// a show; empty otherwise.
    pub works_with_episodes: Vec<String>,
    /// Every identifier on an included work nobody vouches for (its own and
    /// its editions') that came from outside word, with the work's id.
    pub doubtful_identifiers: Vec<(String, IdentifierKey)>,
    /// Included editions that have listings, all of them outside word.
    ///
    /// Read only for a library listing the library has not vouched for yet;
    /// empty otherwise.
    pub outside_editions: Vec<String>,
    /// Expressions of `outside_editions` whose every edition is such an
    /// edition.
    pub outside_expressions: Vec<String>,
}

impl Snapshot {
    /// The edition with `id`, when included.
    #[must_use]
    pub fn edition(&self, id: &str) -> Option<&EditionRow> {
        self.editions.iter().find(|e| e.id == id)
    }

    /// The expression with `id`, when included.
    #[must_use]
    pub fn expression(&self, id: &str) -> Option<&ExpressionRow> {
        self.expressions.iter().find(|e| e.id == id)
    }

    /// The work with `id`, when included.
    #[must_use]
    pub fn work(&self, id: &str) -> Option<&WorkRow> {
        self.works.iter().find(|w| w.id == id)
    }

    /// The work an included edition realises, through its expression.
    #[must_use]
    pub fn work_of_edition(&self, edition_id: &str) -> Option<&WorkRow> {
        let edition = self.edition(edition_id)?;
        let expression = self.expression(&edition.expression_id)?;
        self.work(&expression.work_id)
    }

    /// Checks that every edition and work the snapshot refers to is
    /// included, with each edition's expression and work. A pin whose
    /// edition is gone is ignored, as [`crate::resolve()`] ignores it.
    ///
    /// # Returns
    ///
    /// The first missing reference, described, or `None` when closed.
    #[must_use]
    pub fn is_closed(&self) -> Option<String> {
        let edition_ids = self
            .listing
            .iter()
            .chain(self.parent_listing.iter())
            .map(|l| l.edition_id.as_str())
            .chain(
                self.edition_identifiers
                    .iter()
                    .map(|r| r.edition_id.as_str()),
            )
            .chain(self.overrides.iter().filter_map(|o| match o {
                // A pin to an edition that no longer exists is stale, not a
                // broken reference: `resolve` skips it, so only a present
                // pinned edition must bring its expression and work.
                Override::PinListing { edition_id, .. } => {
                    self.edition(edition_id).map(|e| e.id.as_str())
                }
                Override::IsolateWork { .. } => None,
            }));
        for id in edition_ids {
            let Some(edition) = self.edition(id) else {
                return Some(format!("edition {id}"));
            };
            let Some(expression) = self.expression(&edition.expression_id) else {
                return Some(format!("expression {}", edition.expression_id));
            };
            if self.work(&expression.work_id).is_none() {
                return Some(format!("work {}", expression.work_id));
            }
        }
        for row in &self.work_identifiers {
            if self.work(&row.work_id).is_none() {
                return Some(format!("work {}", row.work_id));
            }
        }
        None
    }
}

/// Why a listing reached the edition it did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkReason {
    /// An Administrator pinned the listing to the edition.
    Pinned,
    /// The listing was stored before and keeps its edition.
    Listing,
    /// A strong identifier named the edition.
    StrongIdentifier,
    /// A weak identifier proposed the edition and its expression and
    /// media kind were compatible.
    WeakIdentifier,
    /// No stored edition matched; a new one is created.
    New,
}

/// How a new edition found its work.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkReason {
    /// A shared work identifier named the work.
    Identifier,
    /// The work matcher found exactly one work.
    Matcher,
    /// No work matched; a new one is created.
    New,
}

/// Something the resolver could not decide alone; recorded for an
/// Administrator (`resolution_conflicts`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Conflict {
    /// The listing's strong identifiers name more than one edition, or an
    /// edition other than the one it reached. None of them were merged.
    StrongIdentifiers {
        /// The editions the identifiers name, the reached one first.
        edition_ids: Vec<String>,
    },
    /// The listing's work identifiers name more than one work, or a work
    /// other than its edition's.
    WorkIdentifiers {
        /// The works the identifiers name, the chosen one first.
        work_ids: Vec<String>,
    },
    /// More than one stored work matches the listing's title and authors,
    /// so it joined none of them.
    AmbiguousWork {
        /// The matching works.
        work_ids: Vec<String>,
    },
    /// A work identifier names a work of a different kind, or a podcast at
    /// another level (a show for an episode, or an episode for a show or a
    /// book); it was not joined.
    WorkKindMismatch {
        /// The work the identifier names.
        work_id: String,
    },
}

/// A `core.events` outbox event the link publishes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// A listing joined an edition, new or existing (`edition_linked`).
    ///
    /// A new catalog listing (a plan with no holding) is not announced: it is
    /// announced by the `holding_added` of the scan that later holds it. A
    /// relink is announced by any plan.
    EditionLinked {
        /// The edition.
        edition_id: String,
        /// The listing.
        listing_id: String,
    },
    /// A rescan changed an existing edition's metadata (`edition_updated`).
    EditionUpdated {
        /// The edition.
        edition_id: String,
    },
    /// A holder gained a listing (`holding_added`).
    HoldingAdded {
        /// The listing.
        listing_id: String,
        /// The holder.
        holder: Holder,
    },
    /// The store started or ended a holder's access to a listing it still
    /// holds (`holding_access_restored`, `holding_access_ended`), such as a
    /// membership title leaving the catalog.
    HoldingAccessChanged {
        /// The listing.
        listing_id: String,
        /// The holder.
        holder: Holder,
        /// The access the holding has now.
        access: HoldingAccess,
    },
}

impl Event {
    /// The event type written to the outbox.
    #[must_use]
    pub fn event_type(&self) -> &'static str {
        match self {
            Self::EditionLinked { .. } => "edition_linked",
            Self::EditionUpdated { .. } => "edition_updated",
            Self::HoldingAdded { .. } => "holding_added",
            Self::HoldingAccessChanged { access, .. } => match access {
                HoldingAccess::Available => "holding_access_restored",
                HoldingAccess::Ended => "holding_access_ended",
            },
        }
    }
}

/// A credit to write on a new work, expression or edition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreditWrite {
    /// The level of the target.
    pub level: Level,
    /// The target's id.
    pub target_id: String,
    /// The credit.
    pub credit: Credit,
    /// Billing position, from 0.
    pub position: u32,
}

/// A show link for a stored episode work that was created before its
/// show was known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkParent {
    /// The episode work.
    pub work_id: String,
    /// The show work it belongs to.
    pub parent_work_id: String,
}

/// A matcher key for a stored work created before its listing named an
/// author, so the work had none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkMatchKey {
    /// The work, whose stored key is empty.
    pub work_id: String,
    /// Its kind; only works of the same kind compete for a key.
    pub kind: WorkKind,
    /// Its show, for an episode; episodes only compete within one show.
    pub parent_work_id: Option<String>,
    /// The key it gains ([`crate::listing::work_match_key`]).
    pub match_key: String,
}

/// A series entry to write on a work.
#[derive(Debug, Clone, PartialEq)]
pub struct SeriesWrite {
    /// The work.
    pub work_id: String,
    /// The language of the recording whose store gave the series, which it
    /// belongs to: a publisher's series of translations is not one of the
    /// original's. `""` when the language is not known.
    pub language: String,
    /// The entry.
    pub entry: SeriesEntry,
}

/// The library's word for a stored work that only outside word had made.
///
/// Everything outside word wrote about the work is replaced: its title,
/// texts, credits and series, and the listing's edition and expression.
/// Another edition keeps its credits when only the library's own listings and
/// identifiers describe it. The
/// identifiers on it become vouched ones; the plan is only made when the
/// listing carries every one of them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkConfirmation {
    /// The work.
    pub work_id: String,
    /// Its title, as the listing gives it.
    pub title: String,
    /// The matcher key it must have, or lack, when the plan is applied.
    pub match_key: String,
    /// Its show, for an episode whose show is known.
    pub parent_work_id: Option<String>,
    /// The listing's edition as the listing describes it.
    pub edition: EditionRow,
    /// That edition's expression as the listing describes it; `None` when
    /// the stored expression is of another kind and stays as it is.
    pub expression: Option<ExpressionRow>,
}

/// Every write one listing's link needs, applied as one atomic batch.
#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    /// Whose word the plan writes.
    pub reported_by: Reporter,
    /// True when a stored listing only outside word had linked is now the
    /// library's word; what outside word said about it is dropped.
    pub listing_confirmed: bool,
    /// The stored work this listing confirms.
    pub work_confirmed: Option<WorkConfirmation>,
    /// The listing row to insert or refresh.
    pub listing: ListingRow,
    /// True when the listing row is new.
    pub listing_is_new: bool,
    /// Why the listing reached its edition.
    pub link: LinkReason,
    /// How a new edition found its work; `None` for an existing edition.
    pub work_reason: Option<WorkReason>,
    /// A new work to insert.
    pub new_work: Option<WorkRow>,
    /// A new expression to insert.
    pub new_expression: Option<ExpressionRow>,
    /// A new edition to insert.
    pub new_edition: Option<EditionRow>,
    /// New metadata for an existing edition a rescan changed.
    pub edition_update: Option<EditionRow>,
    /// True when `edition_update` replaces what outside word alone had said
    /// of the edition, its credits included, rather than fill what it lacks.
    pub edition_retold: bool,
    /// The stored expression of an existing edition with the language,
    /// abridgement or performer key it lacked filled from the listing.
    pub expression_update: Option<ExpressionRow>,
    /// As `edition_retold`, for `expression_update`.
    pub expression_retold: bool,
    /// The show link a stored, show-less episode work gains.
    pub work_parent: Option<WorkParent>,
    /// The matcher key a stored work without one gains.
    pub work_match_key: Option<WorkMatchKey>,
    /// Identifiers outside word gave a doubtful work the library's listing
    /// does not name, taken off it before the ones below are attached.
    pub identifiers_taken: Vec<IdentifierKey>,
    /// Edition identifiers to attach.
    pub edition_identifiers: Vec<EditionIdentifierRow>,
    /// Work identifiers to attach.
    pub work_identifiers: Vec<WorkIdentifierRow>,
    /// Credits for the work, expression and edition the listing reached,
    /// for each of them that has none yet.
    pub credits: Vec<CreditWrite>,
    /// Series entries for the work, when it has none in the listing's
    /// language yet.
    pub series: Vec<SeriesWrite>,
    /// The holding to insert or refresh; `None` for a catalog listing
    /// nobody holds ([`crate::resolve_catalog`]).
    pub holding: Option<HoldingRow>,
    /// True when the holding is new.
    pub holding_is_new: bool,
    /// True when a stored holding's entitlement or purchase date changes.
    pub holding_changed: bool,
    /// Decisions left to an Administrator.
    pub conflicts: Vec<Conflict>,
    /// Events to publish.
    pub events: Vec<Event>,
}

impl Plan {
    /// True when applying the plan would change nothing but timestamps:
    /// no new rows, no metadata or holding change, no conflict and no
    /// event.
    #[must_use]
    pub fn is_noop(&self) -> bool {
        !self.listing_is_new
            && !self.listing_confirmed
            && self.work_confirmed.is_none()
            && !self.holding_is_new
            && !self.holding_changed
            && self.new_work.is_none()
            && self.new_expression.is_none()
            && self.new_edition.is_none()
            && self.edition_update.is_none()
            && self.expression_update.is_none()
            && self.work_parent.is_none()
            && self.work_match_key.is_none()
            && self.identifiers_taken.is_empty()
            && self.edition_identifiers.is_empty()
            && self.work_identifiers.is_empty()
            && self.credits.is_empty()
            && self.series.is_empty()
            && self.events.is_empty()
    }
}
