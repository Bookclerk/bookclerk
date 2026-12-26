//! The resolver: one listing and a snapshot in, one plan of writes out.
//!
//! The steps follow the library data model ADR:
//!
//! 1. **Edition.** An Administrator's pin wins. A listing seen before keeps
//!    its edition. Otherwise a strong identifier names the edition, and
//!    failing that a weak identifier (an ISBN) proposes one that is accepted
//!    only when its media kind, work kind and expression are compatible and
//!    it holds no different value for one of the listing's strong schemes.
//!    Strong identifiers that name different editions are never merged; the
//!    conflict is recorded.
//! 2. **Work**, for a new edition: a shared work identifier, else the work
//!    matcher (cleaned title and authors, same kind, and for an episode the
//!    same parent show), else a new work. Two matching works means the
//!    listing joins neither and the conflict is recorded.
//! 3. **Expression** within the work: same kind, known and equal language
//!    and abridgement, and equal performer credits. Unknown values never
//!    match, so missing data makes a new expression rather than a wrong merge.

use std::collections::BTreeSet;

use crate::identifiers::IdentifierKey;
use crate::kinds::{Abridgement, ExpressionKind, Level, Strength, WorkKind};
use crate::listing::{HoldingDraft, Listing, ListingKey};
use crate::model::{
    Conflict, CreditWrite, EditionIdentifierRow, EditionRow, Event, ExpressionRow, HoldingRow,
    LinkReason, ListingRow, Override, Plan, SeriesWrite, Snapshot, WorkIdentifierRow, WorkMatchKey,
    WorkParent, WorkReason, WorkRow,
};

/// The kind of row a new id is minted for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntityKind {
    /// A work.
    Work,
    /// An expression.
    Expression,
    /// An edition.
    Edition,
    /// A store listing.
    Listing,
}

/// Mints ids for new rows; the store uses UUIDs, tests use counters.
pub trait IdSource {
    /// A fresh id, never returned before, for a new row of `kind`.
    fn next_id(&mut self, kind: EntityKind) -> String;

    /// The id for a new edition first seen through the listing `key`.
    ///
    /// The store derives it from `key`, so every node that resolves the same
    /// listing first mints the same edition id. The resolver mints an
    /// edition only for a listing with no stored edition, but that
    /// listing's first edition can outlive it (holding other listings), so
    /// a caller deriving ids must check the id is free; the store mints a
    /// random one when it is not. The default is [`IdSource::next_id`].
    fn edition_id(&mut self, key: &ListingKey) -> String {
        let _ = key;
        self.next_id(EntityKind::Edition)
    }
}

/// Whether a stored expression may take `listing`.
///
/// Kinds must be equal; language (in its canonical spelling) and
/// abridgement must be known on both sides and equal; the performer credit keys must be equal and, except
/// for the text itself, non-empty.
fn expression_compatible(expression: &ExpressionRow, listing: &Listing) -> bool {
    let credit_key = listing.expression_credit_key();
    expression.kind == listing.expression_kind
        // Rows stored before languages were canonical may still spell the
        // language the store's way, so the stored side is canonicalised too.
        && matches!(
            (&expression.language, &listing.language),
            (Some(a), Some(b)) if crate::listing::canonical_language(a) == *b
        )
        && expression.abridgement != Abridgement::Unknown
        && expression.abridgement == listing.abridgement
        && expression.credit_key == credit_key
        && (listing.expression_kind == ExpressionKind::Text || !credit_key.is_empty())
}

/// Whether `edition_id` holds a different value for one of the listing's
/// strong identifier schemes in the same marketplace.
fn strong_clash(snapshot: &Snapshot, edition_id: &str, listing: &Listing) -> bool {
    listing
        .edition_identifiers()
        .filter(|key| key.strength() == Strength::Strong)
        .any(|key| clashes(snapshot, edition_id, key))
}

/// Whether `edition_id` holds another value of `key`'s scheme and marketplace.
fn clashes(snapshot: &Snapshot, edition_id: &str, key: &IdentifierKey) -> bool {
    snapshot.edition_identifiers.iter().any(|row| {
        row.edition_id == edition_id
            && row.key.scheme == key.scheme
            && row.key.marketplace == key.marketplace
            && row.key.value != key.value
    })
}

/// Included editions holding `key`, in id order.
fn owners<'a>(snapshot: &'a Snapshot, key: &IdentifierKey) -> Vec<&'a str> {
    let set: BTreeSet<&str> = snapshot
        .edition_identifiers
        .iter()
        .filter(|row| &row.key == key && snapshot.edition(&row.edition_id).is_some())
        .map(|row| row.edition_id.as_str())
        .collect();
    set.into_iter().collect()
}

/// Included works holding the work identifier `key`, in id order.
fn work_owners<'a>(snapshot: &'a Snapshot, key: &IdentifierKey) -> Vec<&'a str> {
    let set: BTreeSet<&str> = snapshot
        .work_identifiers
        .iter()
        .filter(|row| &row.key == key && snapshot.work(&row.work_id).is_some())
        .map(|row| row.work_id.as_str())
        .collect();
    set.into_iter().collect()
}

/// Pushes `items` onto `out` in order, skipping ones already there.
fn push_unique(out: &mut Vec<String>, items: impl IntoIterator<Item = String>) {
    for item in items {
        if !out.contains(&item) {
            out.push(item);
        }
    }
}

/// The show work of an episode listing's parent listing, once the parent
/// has been resolved to a podcast show.
fn parent_show<'a>(snapshot: &'a Snapshot, listing: &Listing) -> Option<&'a WorkRow> {
    if !listing.is_episode() {
        return None;
    }
    snapshot
        .parent_listing
        .as_ref()
        .filter(|row| Some(&row.key) == listing.parent_key().as_ref())
        .and_then(|row| snapshot.work_of_edition(&row.edition_id))
        .filter(|w| w.kind == WorkKind::Podcast && w.parent_work_id.is_none())
}

/// Whether `work` sits at the listing's level of a podcast: an episode
/// never joins its own show or an episode of another show, and a book or a
/// show never joins an episode.
///
/// # Arguments
///
/// * `work` - The candidate work.
/// * `listing` - The listing looking for a work.
/// * `show` - The listing's resolved show, for an episode whose show is known.
fn fits_level(work: &WorkRow, listing: &Listing, show: Option<&str>) -> bool {
    if !listing.is_episode() {
        return work.parent_work_id.is_none();
    }
    show.is_none_or(|show| {
        work.id != show
            && work
                .parent_work_id
                .as_deref()
                .is_none_or(|parent| parent == show)
    })
}

/// The edition a weak identifier proposes and the listing may join.
///
/// An episode never joins an episode of another show: a candidate whose
/// work has a show must have the listing's show, when that is known.
fn weak_candidate(snapshot: &Snapshot, listing: &Listing) -> Option<String> {
    let show = parent_show(snapshot, listing).map(|w| w.id.as_str());
    for key in listing
        .edition_identifiers()
        .filter(|key| key.strength() == Strength::Weak)
    {
        for edition_id in owners(snapshot, key) {
            let Some(edition) = snapshot.edition(edition_id) else {
                continue;
            };
            let Some(expression) = snapshot.expression(&edition.expression_id) else {
                continue;
            };
            let Some(work) = snapshot.work(&expression.work_id) else {
                continue;
            };
            if edition.media_kind == listing.media_kind
                && work.kind == listing.work_kind
                && fits_level(work, listing, show)
                && expression_compatible(expression, listing)
                && !strong_clash(snapshot, edition_id, listing)
            {
                return Some(edition_id.to_string());
            }
        }
    }
    None
}

/// The work a new edition joins, and how it was found.
fn find_work(
    snapshot: &Snapshot,
    listing: &Listing,
    parent_work_id: Option<&str>,
    conflicts: &mut Vec<Conflict>,
) -> Option<(WorkRow, WorkReason)> {
    let mut by_identifier = Vec::new();
    for key in listing.work_identifiers() {
        push_unique(
            &mut by_identifier,
            work_owners(snapshot, key).into_iter().map(str::to_string),
        );
    }
    // The first identified work of the listing's kind wins; the conflict
    // names it first.
    let chosen = by_identifier.iter().position(|id| {
        snapshot
            .work(id)
            .is_some_and(|w| w.kind == listing.work_kind && fits_level(w, listing, parent_work_id))
    });
    if by_identifier.len() > 1 {
        let mut work_ids = by_identifier.clone();
        if let Some(index) = chosen {
            let id = work_ids.remove(index);
            work_ids.insert(0, id);
        }
        conflicts.push(Conflict::WorkIdentifiers { work_ids });
    }
    if let Some(work) = chosen.and_then(|index| snapshot.work(&by_identifier[index])) {
        return Some((work.clone(), WorkReason::Identifier));
    }
    if let Some(first) = by_identifier.first().and_then(|id| snapshot.work(id)) {
        conflicts.push(Conflict::WorkKindMismatch {
            work_id: first.id.clone(),
        });
    }

    let key = listing.work_match_key();
    if key.is_empty() {
        return None;
    }
    let isolated: BTreeSet<&str> = snapshot
        .overrides
        .iter()
        .filter_map(|o| match o {
            Override::IsolateWork { work_id } => Some(work_id.as_str()),
            Override::PinListing { .. } => None,
        })
        .collect();
    let mut matches: Vec<&WorkRow> = snapshot
        .works
        .iter()
        .filter(|w| {
            w.match_key == key
                && w.kind == listing.work_kind
                && !isolated.contains(w.id.as_str())
                && if listing.is_episode() {
                    // An episode only matches an episode of its own show.
                    parent_work_id.is_some() && w.parent_work_id.as_deref() == parent_work_id
                } else {
                    // A book or a show never matches an episode.
                    w.parent_work_id.is_none()
                }
        })
        .collect();
    matches.sort_by(|a, b| a.id.cmp(&b.id));
    matches.dedup_by(|a, b| a.id == b.id);
    match matches.as_slice() {
        [] => None,
        [only] => Some(((*only).clone(), WorkReason::Matcher)),
        many => {
            conflicts.push(Conflict::AmbiguousWork {
                work_ids: many.iter().map(|w| w.id.clone()).collect(),
            });
            None
        }
    }
}

/// Credits of `listing` at `level`, as writes on `target_id`.
fn credit_writes(listing: &Listing, level: Level, target_id: &str) -> Vec<CreditWrite> {
    listing
        .credits_at(level)
        .zip(0u32..)
        .map(|(credit, position)| CreditWrite {
            level,
            target_id: target_id.to_string(),
            credit: credit.clone(),
            position,
        })
        .collect()
}

/// Resolves one listing against a snapshot of the stored rows.
///
/// # Arguments
///
/// * `listing` - The validated listing.
/// * `holding` - Who holds it and how.
/// * `snapshot` - The stored rows that bear on it ([`Snapshot`] states
///   what the caller must include).
/// * `ids` - Mints ids for the rows the plan creates.
///
/// # Returns
///
/// The plan of writes. Resolving the same listing again after applying
/// the plan returns a plan for which [`Plan::is_noop`] holds.
pub fn resolve(
    listing: &Listing,
    holding: &HoldingDraft,
    snapshot: &Snapshot,
    ids: &mut dyn IdSource,
) -> Plan {
    resolve_with(listing, Some(holding), snapshot, ids)
}

/// Resolves a catalog listing (a title a store sells that nobody in the
/// library holds) against a snapshot of the stored rows.
///
/// The listing reaches a work, an expression and an edition exactly as
/// [`resolve`] would place it, so a later scan of the same product finds
/// the same rows; the plan carries no holding, so the library does not
/// hold the edition.
///
/// # Arguments
///
/// * `listing` - The validated listing.
/// * `snapshot` - The stored rows that bear on it.
/// * `ids` - Mints ids for the rows the plan creates.
///
/// # Returns
///
/// The plan of writes, with [`Plan::holding`] set to `None`.
pub fn resolve_catalog(listing: &Listing, snapshot: &Snapshot, ids: &mut dyn IdSource) -> Plan {
    resolve_with(listing, None, snapshot, ids)
}

/// [`resolve`] and [`resolve_catalog`]: the plan for `listing`, with a
/// holding when `holding` is set.
fn resolve_with(
    listing: &Listing,
    holding: Option<&HoldingDraft>,
    snapshot: &Snapshot,
    ids: &mut dyn IdSource,
) -> Plan {
    let mut conflicts = Vec::new();

    let pinned = snapshot.overrides.iter().find_map(|o| match o {
        Override::PinListing {
            listing: key,
            edition_id,
        } if *key == listing.key && snapshot.edition(edition_id).is_some() => {
            Some(edition_id.clone())
        }
        Override::PinListing { .. } | Override::IsolateWork { .. } => None,
    });
    let stored = snapshot
        .listing
        .as_ref()
        .filter(|row| row.key == listing.key && snapshot.edition(&row.edition_id).is_some());
    let mut strong_owners = Vec::new();
    for key in listing
        .edition_identifiers()
        .filter(|key| key.strength() == Strength::Strong)
    {
        push_unique(
            &mut strong_owners,
            owners(snapshot, key).into_iter().map(str::to_string),
        );
    }

    let found = if let Some(edition_id) = pinned {
        Some((edition_id, LinkReason::Pinned))
    } else if let Some(row) = stored {
        Some((row.edition_id.clone(), LinkReason::Listing))
    } else if let Some(first) = strong_owners.first() {
        Some((first.clone(), LinkReason::StrongIdentifier))
    } else {
        weak_candidate(snapshot, listing).map(|id| (id, LinkReason::WeakIdentifier))
    };

    let mut new_work = None;
    let mut new_expression = None;
    let mut new_edition = None;
    let mut work_reason = None;
    let (edition_id, link, work_id) = match found {
        Some((edition_id, link)) => {
            let work_id = snapshot
                .work_of_edition(&edition_id)
                .map(|w| w.id.clone())
                .unwrap_or_default();
            (edition_id, link, work_id)
        }
        None => {
            let parent_work_id = parent_show(snapshot, listing).map(|w| w.id.clone());
            let (work, reason) =
                match find_work(snapshot, listing, parent_work_id.as_deref(), &mut conflicts) {
                    Some((work, reason)) => (work, reason),
                    None => {
                        let work = WorkRow {
                            id: ids.next_id(EntityKind::Work),
                            kind: listing.work_kind,
                            title: listing.title.clone(),
                            // An episode whose show is not resolved yet
                            // gets no key, so a show listing can never
                            // match it by text; it gains one when it is
                            // linked to its show.
                            match_key: if listing.is_episode() && parent_work_id.is_none() {
                                String::new()
                            } else {
                                listing.work_match_key()
                            },
                            parent_work_id,
                        };
                        new_work = Some(work.clone());
                        (work, WorkReason::New)
                    }
                };
            work_reason = Some(reason);
            let expression = (reason != WorkReason::New)
                .then(|| {
                    let mut candidates: Vec<&ExpressionRow> = snapshot
                        .expressions
                        .iter()
                        .filter(|e| e.work_id == work.id && expression_compatible(e, listing))
                        .collect();
                    candidates.sort_by(|a, b| a.id.cmp(&b.id));
                    candidates.first().map(|e| e.id.clone())
                })
                .flatten();
            let expression_id = match expression {
                Some(id) => id,
                None => {
                    let row = ExpressionRow {
                        id: ids.next_id(EntityKind::Expression),
                        work_id: work.id.clone(),
                        kind: listing.expression_kind,
                        language: listing.language.clone(),
                        abridgement: listing.abridgement,
                        credit_key: listing.expression_credit_key(),
                    };
                    let id = row.id.clone();
                    new_expression = Some(row);
                    id
                }
            };
            let edition = EditionRow {
                id: ids.edition_id(&listing.key),
                expression_id,
                media_kind: listing.media_kind,
                title: listing.title.clone(),
                subtitle: listing.subtitle.clone(),
                published_at: listing.published_at.clone(),
                duration_minutes: listing.duration_minutes,
            };
            let edition_id = edition.id.clone();
            new_edition = Some(edition);
            (edition_id, LinkReason::New, work.id)
        }
    };

    if strong_owners.iter().any(|owner| *owner != edition_id) {
        let mut edition_ids = vec![edition_id.clone()];
        push_unique(&mut edition_ids, strong_owners.iter().cloned());
        conflicts.push(Conflict::StrongIdentifiers { edition_ids });
    }

    let mut edition_identifiers = Vec::new();
    for key in listing.edition_identifiers() {
        let held = snapshot
            .edition_identifiers
            .iter()
            .any(|row| row.edition_id == edition_id && &row.key == key);
        if held {
            continue;
        }
        if key.strength() == Strength::Strong {
            // Owned elsewhere (a conflict recorded above), or a second value
            // of a scheme the edition already has: never attached.
            if !owners(snapshot, key).is_empty() {
                continue;
            }
            if clashes(snapshot, &edition_id, key) {
                let conflict = Conflict::StrongIdentifiers {
                    edition_ids: vec![edition_id.clone()],
                };
                if !conflicts.contains(&conflict) {
                    conflicts.push(conflict);
                }
                continue;
            }
            // Two strong values of one scheme on one listing: keep the first
            // and record the clash, as a later resolve against the stored
            // edition would.
            if edition_identifiers
                .iter()
                .any(|row: &EditionIdentifierRow| {
                    row.key.scheme == key.scheme && row.key.marketplace == key.marketplace
                })
            {
                let conflict = Conflict::StrongIdentifiers {
                    edition_ids: vec![edition_id.clone()],
                };
                if !conflicts.contains(&conflict) {
                    conflicts.push(conflict);
                }
                continue;
            }
        }
        edition_identifiers.push(EditionIdentifierRow {
            edition_id: edition_id.clone(),
            key: key.clone(),
        });
    }

    let mut work_identifiers = Vec::new();
    if !work_id.is_empty() {
        for key in listing.work_identifiers() {
            let holders = work_owners(snapshot, key);
            if holders.contains(&work_id.as_str()) {
                continue;
            }
            if holders.is_empty() {
                work_identifiers.push(WorkIdentifierRow {
                    work_id: work_id.clone(),
                    key: key.clone(),
                });
                continue;
            }
            let mut work_ids = vec![work_id.clone()];
            push_unique(&mut work_ids, holders.into_iter().map(str::to_string));
            let conflict = Conflict::WorkIdentifiers { work_ids };
            if !conflicts.contains(&conflict) {
                conflicts.push(conflict);
            }
        }
    }

    // Credits and series go on every level that has none yet, so a new
    // entity gets the listing's, and one whose credits a failed batch never
    // wrote gets them on the next scan.
    let expression_id = new_expression.as_ref().map_or_else(
        || {
            snapshot
                .edition(&edition_id)
                .map(|e| e.expression_id.clone())
                .unwrap_or_default()
        },
        |e| e.id.clone(),
    );
    let uncredited = |level: Level, id: &str| {
        !id.is_empty()
            && !snapshot
                .credited
                .iter()
                .any(|(l, target)| *l == level && target == id)
    };
    let mut credits = Vec::new();
    for (level, target) in [
        (Level::Work, work_id.as_str()),
        (Level::Expression, expression_id.as_str()),
        (Level::Edition, edition_id.as_str()),
    ] {
        if uncredited(level, target) {
            credits.extend(credit_writes(listing, level, target));
        }
    }
    let mut series = Vec::new();
    // A series belongs to the language whose store gave it, so each language
    // of a work gets its own. One of no known language stands for all.
    let language = listing
        .language
        .clone()
        .or_else(|| {
            snapshot
                .expression(&expression_id)
                .and_then(|x| x.language.as_deref())
                .map(crate::listing::canonical_language)
        })
        .unwrap_or_default();
    let has_series = snapshot.series_languages.iter().any(|(work, known)| {
        *work == work_id && (language.is_empty() || known.is_empty() || *known == language)
    });
    if !work_id.is_empty() && !has_series {
        series.extend(listing.series.iter().map(|entry| SeriesWrite {
            work_id: work_id.clone(),
            language: language.clone(),
            entry: entry.clone(),
        }));
    }

    // A listing joining a stored edition only fills what the edition
    // lacks: two listings of one edition that disagree must not overwrite
    // each other on every scan.
    let edition_update = match link {
        LinkReason::Listing
        | LinkReason::Pinned
        | LinkReason::StrongIdentifier
        | LinkReason::WeakIdentifier => snapshot.edition(&edition_id).and_then(|current| {
            let updated = EditionRow {
                subtitle: current
                    .subtitle
                    .clone()
                    .or_else(|| listing.subtitle.clone()),
                published_at: current
                    .published_at
                    .clone()
                    .or_else(|| listing.published_at.clone()),
                duration_minutes: current.duration_minutes.or(listing.duration_minutes),
                ..current.clone()
            };
            (updated != *current).then_some(updated)
        }),
        LinkReason::New => None,
    };
    // The same fill-only rule for the edition's expression: what an
    // earlier scan did not know (language, abridgement, performers)
    // becomes known, so later listings can pass `expression_compatible`.
    // A listing of another expression kind fills nothing.
    let expression_update = match link {
        LinkReason::Listing
        | LinkReason::Pinned
        | LinkReason::StrongIdentifier
        | LinkReason::WeakIdentifier => snapshot
            .edition(&edition_id)
            .and_then(|edition| snapshot.expression(&edition.expression_id))
            .filter(|current| current.kind == listing.expression_kind)
            .and_then(|current| {
                let updated = ExpressionRow {
                    language: current
                        .language
                        .clone()
                        .or_else(|| listing.language.clone()),
                    abridgement: match current.abridgement {
                        Abridgement::Unknown => listing.abridgement,
                        Abridgement::Unabridged | Abridgement::Abridged => current.abridgement,
                    },
                    credit_key: if current.credit_key.is_empty() {
                        listing.expression_credit_key()
                    } else {
                        current.credit_key.clone()
                    },
                    ..current.clone()
                };
                (updated != *current).then_some(updated)
            }),
        LinkReason::New => None,
    };

    let (listing_row, listing_is_new, relinked) = match stored {
        Some(row) => (
            ListingRow {
                edition_id: edition_id.clone(),
                ..row.clone()
            },
            false,
            row.edition_id != edition_id,
        ),
        None => (
            ListingRow {
                id: snapshot
                    .listing
                    .as_ref()
                    .filter(|row| row.key == listing.key)
                    .map_or_else(|| ids.next_id(EntityKind::Listing), |row| row.id.clone()),
                key: listing.key.clone(),
                edition_id: edition_id.clone(),
            },
            snapshot
                .listing
                .as_ref()
                .is_none_or(|row| row.key != listing.key),
            true,
        ),
    };

    let stored_holding = holding.and_then(|holding| {
        snapshot
            .holding
            .as_ref()
            .filter(|h| h.listing_id == listing_row.id && h.holder == holding.holder)
    });
    let holding_row = holding.map(|holding| HoldingRow {
        listing_id: listing_row.id.clone(),
        holder: holding.holder.clone(),
        entitlement: holding.entitlement,
        access: holding.access,
        purchased_at: holding
            .purchased_at
            .clone()
            .or_else(|| stored_holding.and_then(|h| h.purchased_at.clone())),
    });
    let holding_is_new = holding_row.is_some() && stored_holding.is_none();
    // A write that does not report access is not a scan: it leaves the
    // stored terms (entitlement and access), so those alone are no change.
    let holding_changed = stored_holding
        .zip(holding_row.as_ref())
        .is_some_and(|(stored, row)| {
            let kept = match row.access {
                Some(_) => row.clone(),
                None => HoldingRow {
                    entitlement: stored.entitlement,
                    access: stored.access,
                    ..row.clone()
                },
            };
            *stored != kept
        });

    // An episode first seen before its show is stored without one; link it
    // once the show's listing has been resolved.
    let work_parent = if listing.is_episode() && new_work.is_none() {
        let show = parent_show(snapshot, listing);
        snapshot
            .work(&work_id)
            // A work with episodes of its own is a show the listing reached by
            // identifier; it never moves under another show.
            .filter(|w| {
                w.kind == WorkKind::Podcast
                    && w.parent_work_id.is_none()
                    && !snapshot.works_with_episodes.contains(&w.id)
            })
            .zip(show)
            .filter(|(episode, show)| episode.id != show.id)
            .map(|(episode, show)| WorkParent {
                work_id: episode.id.clone(),
                parent_work_id: show.id.clone(),
            })
    } else {
        None
    };

    // A work first stored from a listing without an author has no matcher
    // key; it gains one from a later listing that names the author, unless
    // another work already holds that key. An episode gaining its show in
    // this plan is judged under that show, so the key comes in the same
    // plan rather than on the next scan.
    let work_match_key = if new_work.is_none() {
        let key = listing.work_match_key();
        snapshot
            .work(&work_id)
            .filter(|w| w.match_key.is_empty() && w.kind == listing.work_kind && !key.is_empty())
            .map(|w| {
                let parent = match &work_parent {
                    Some(late) if late.work_id == w.id => Some(late.parent_work_id.clone()),
                    _ => w.parent_work_id.clone(),
                };
                (w, parent)
            })
            // An episode still waiting for its show stays keyless.
            .filter(|(_, parent)| !listing.is_episode() || parent.is_some())
            .filter(|(w, parent)| {
                !snapshot.works.iter().any(|other| {
                    other.id != w.id
                        && other.match_key == key
                        && other.kind == w.kind
                        && other.parent_work_id == *parent
                })
            })
            .map(|(w, parent)| WorkMatchKey {
                work_id: w.id.clone(),
                kind: w.kind,
                parent_work_id: parent,
                match_key: key,
            })
    } else {
        None
    };

    // A new catalog listing holds nothing, so its link is not announced; the
    // scan that later holds it announces it with `holding_added`. A relink or
    // a fill of a stored edition changes rows the library may hold, so those
    // are announced whichever plan makes them.
    let mut events = Vec::new();
    if (relinked && !listing_is_new) || (holding_row.is_some() && listing_is_new) {
        events.push(Event::EditionLinked {
            edition_id: edition_id.clone(),
            listing_id: listing_row.id.clone(),
        });
    }
    if edition_update.is_some() || expression_update.is_some() {
        events.push(Event::EditionUpdated {
            edition_id: edition_id.clone(),
        });
    }
    if let Some(row) = holding_row.as_ref().filter(|_| holding_is_new) {
        events.push(Event::HoldingAdded {
            listing_id: listing_row.id.clone(),
            holder: row.holder.clone(),
        });
    }
    if let Some((stored, row, access)) = stored_holding
        .zip(holding_row.as_ref())
        .and_then(|(stored, row)| row.access.map(|access| (stored, row, access)))
        .filter(|(stored, _, access)| stored.access != Some(*access))
    {
        events.push(Event::HoldingAccessChanged {
            listing_id: stored.listing_id.clone(),
            holder: row.holder.clone(),
            access,
        });
    }

    Plan {
        listing: listing_row,
        listing_is_new,
        link,
        work_reason,
        new_work,
        new_expression,
        new_edition,
        edition_update,
        expression_update,
        work_parent,
        work_match_key,
        edition_identifiers,
        work_identifiers,
        credits,
        series,
        holding: holding_row,
        holding_is_new,
        holding_changed,
        conflicts,
        events,
    }
}
