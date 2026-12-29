//! An in-memory library that reads snapshots and applies plans.
//!
//! It keeps the same rows and the same constraints as the SQL tables
//! (unique strong identifiers, unique listings, rows that reference rows
//! which exist), so tests and the fuzz oracle can resolve sequences of
//! listings without a database. The store's SQL reads follow
//! [`MemoryCatalog::snapshot`] and its batch writes follow
//! [`MemoryCatalog::apply`].

use std::collections::{BTreeMap, BTreeSet};

use crate::identifiers::IdentifierKey;
use crate::kinds::{HoldingAccess, Level};
use crate::listing::{Credit, Holder, HoldingDraft, Listing, ListingKey, Reporter};
use crate::model::{
    Conflict, EditionIdentifierRow, EditionRow, ExpressionRow, HoldingRow, LinkReason, ListingRow,
    Override, Plan, SeriesWrite, Snapshot, WorkConfirmation, WorkIdentifierRow, WorkReason,
    WorkRow,
};
use crate::resolve::{resolve, EntityKind, IdSource};

/// Mints sequential ids (`work-1`, `edition-1`, …) for tests and fuzzing.
#[derive(Debug, Default, Clone)]
pub struct CounterIds {
    /// The last number handed out.
    next: u64,
}

impl IdSource for CounterIds {
    fn next_id(&mut self, kind: EntityKind) -> String {
        self.next += 1;
        let prefix = match kind {
            EntityKind::Work => "work",
            EntityKind::Expression => "expression",
            EntityKind::Edition => "edition",
            EntityKind::Listing => "listing",
        };
        format!("{prefix}-{}", self.next)
    }
}

/// A plan broke a constraint the SQL schema enforces.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApplyError(pub String);

impl std::fmt::Display for ApplyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "plan breaks a constraint: {}", self.0)
    }
}

impl std::error::Error for ApplyError {}

/// What linked one listing, kept for the oracle.
#[derive(Debug, Clone, PartialEq)]
pub struct LinkRecord {
    /// The listing as resolved.
    pub listing: Listing,
    /// Who held it.
    pub holding: HoldingDraft,
    /// The edition it reached.
    pub edition_id: String,
    /// Why.
    pub link: LinkReason,
    /// How a new edition found its work.
    pub work_reason: Option<WorkReason>,
    /// The parent show's work when the listing was linked, for an episode.
    pub parent_work_id: Option<String>,
}

/// The in-memory library.
#[derive(Debug, Default, Clone)]
pub struct MemoryCatalog {
    /// Works by id.
    pub works: BTreeMap<String, WorkRow>,
    /// Expressions by id.
    pub expressions: BTreeMap<String, ExpressionRow>,
    /// Editions by id.
    pub editions: BTreeMap<String, EditionRow>,
    /// Edition identifiers.
    pub edition_identifiers: BTreeSet<EditionIdentifierRow>,
    /// The edition identifiers only outside word gave.
    pub doubtful_edition_identifiers: BTreeSet<EditionIdentifierRow>,
    /// Work identifiers by key (unique).
    pub work_identifiers: BTreeMap<IdentifierKey, String>,
    /// The work identifiers only outside word gave.
    pub doubtful_work_identifiers: BTreeSet<IdentifierKey>,
    /// Listings by key.
    pub listings: BTreeMap<ListingKey, ListingRow>,
    /// Holdings by listing id and holder.
    pub holdings: BTreeMap<(String, Holder), HoldingRow>,
    /// Credits written: level, target id, credit and billing position.
    pub credits: Vec<(Level, String, Credit, u32)>,
    /// Series entries written.
    pub series: Vec<SeriesWrite>,
    /// Overrides.
    pub overrides: Vec<Override>,
    /// Conflicts recorded, de-duplicated.
    pub conflicts: Vec<Conflict>,
    /// Every link made, in order.
    pub links: Vec<LinkRecord>,
    /// Ids for new rows.
    pub ids: CounterIds,
}

impl MemoryCatalog {
    /// The identifiers only outside word gave `work_id` and its editions.
    fn doubtful_identifiers_of(&self, work_id: &str) -> Vec<IdentifierKey> {
        let on_editions = self
            .doubtful_edition_identifiers
            .iter()
            .filter(|row| {
                self.editions
                    .get(&row.edition_id)
                    .and_then(|e| self.expressions.get(&e.expression_id))
                    .is_some_and(|x| x.work_id == work_id)
            })
            .map(|row| row.key.clone());
        let on_work = self
            .doubtful_work_identifiers
            .iter()
            .filter(|key| self.work_identifiers.get(*key).map(String::as_str) == Some(work_id))
            .cloned();
        on_editions.chain(on_work).collect()
    }

    /// The editions among `editions` that have listings, all of them outside
    /// word, and the expressions whose every edition is such an edition.
    fn outside_only(&self, editions: &[EditionRow]) -> (Vec<String>, Vec<String>) {
        let told = |edition: &EditionRow| {
            let mut on_it = self
                .listings
                .values()
                .filter(|row| row.edition_id == edition.id)
                .peekable();
            on_it.peek().is_some() && on_it.all(|row| !row.vouched)
        };
        let editions: Vec<&EditionRow> = editions.iter().filter(|e| told(e)).collect();
        let expressions: BTreeSet<&String> = editions
            .iter()
            .map(|e| &e.expression_id)
            .filter(|id| {
                self.editions
                    .values()
                    .filter(|e| e.expression_id == **id)
                    .all(told)
            })
            .collect();
        (
            editions.iter().map(|e| e.id.clone()).collect(),
            expressions.into_iter().cloned().collect(),
        )
    }

    /// Applies the library's word for a work outside word had made.
    fn confirm(&mut self, confirmed: &WorkConfirmation) -> Result<(), ApplyError> {
        let id = &confirmed.work_id;
        let Some(work) = self.works.get_mut(id) else {
            return Err(ApplyError(format!("confirmed work {id} missing")));
        };
        if work.vouched || work.match_key != confirmed.match_key {
            return Err(ApplyError(format!("work {id} is not the one confirmed")));
        }
        work.vouched = true;
        work.title.clone_from(&confirmed.title);
        let expressions: BTreeSet<String> = self
            .expressions
            .values()
            .filter(|x| x.work_id == *id)
            .map(|x| x.id.clone())
            .collect();
        let editions: BTreeSet<String> = self
            .editions
            .values()
            .filter(|e| expressions.contains(&e.expression_id))
            .map(|e| e.id.clone())
            .collect();
        // An edition only the library's own listings and identifiers describe
        // keeps its credits. The listing's own gets the listing's.
        let retold: BTreeSet<&String> = editions
            .iter()
            .filter(|edition| {
                let on_it = || {
                    let listings = self.listings.values();
                    listings.filter(|row| row.edition_id == **edition)
                };
                **edition == confirmed.edition.id
                    || on_it().next().is_none()
                    || on_it().any(|row| !row.vouched)
                    || self
                        .doubtful_edition_identifiers
                        .iter()
                        .any(|row| row.edition_id == **edition)
            })
            .collect();
        let retold_expressions: BTreeSet<&String> = self
            .editions
            .values()
            .filter(|e| retold.contains(&e.id))
            .map(|e| &e.expression_id)
            .collect();
        self.credits.retain(|(level, target, _, _)| match level {
            Level::Work => target != id,
            Level::Expression => !retold_expressions.contains(target),
            Level::Edition => !retold.contains(target),
        });
        self.series.retain(|write| write.work_id != *id);
        self.doubtful_edition_identifiers
            .retain(|row| !editions.contains(&row.edition_id));
        let on_work = &self.work_identifiers;
        self.doubtful_work_identifiers
            .retain(|key| on_work.get(key) != Some(id));
        self.editions
            .insert(confirmed.edition.id.clone(), confirmed.edition.clone());
        if let Some(expression) = &confirmed.expression {
            self.expressions
                .insert(expression.id.clone(), expression.clone());
        }
        Ok(())
    }

    /// Reads the snapshot [`resolve`] needs for `listing` and `holder`.
    ///
    /// # Arguments
    ///
    /// * `listing` - The listing to resolve.
    /// * `holder` - Who holds it.
    ///
    /// # Returns
    ///
    /// Every stored row that bears on the listing, per [`Snapshot`].
    #[must_use]
    pub fn snapshot(&self, listing: &Listing, holder: &Holder) -> Snapshot {
        let stored = self.listings.get(&listing.key).cloned();
        let parent = listing
            .parent_key()
            .and_then(|key| self.listings.get(&key).cloned());
        let keys: BTreeSet<&IdentifierKey> = listing.edition_identifiers().collect();
        let pins: Vec<Override> = self
            .overrides
            .iter()
            .filter(
                |o| matches!(o, Override::PinListing { listing: key, .. } if *key == listing.key),
            )
            .cloned()
            .collect();

        let mut edition_ids: BTreeSet<String> = BTreeSet::new();
        edition_ids.extend(stored.iter().map(|l| l.edition_id.clone()));
        edition_ids.extend(parent.iter().map(|l| l.edition_id.clone()));
        edition_ids.extend(pins.iter().filter_map(|o| match o {
            Override::PinListing { edition_id, .. } => Some(edition_id.clone()),
            Override::IsolateWork { .. } => None,
        }));
        edition_ids.extend(
            self.edition_identifiers
                .iter()
                .filter(|row| keys.contains(&row.key))
                .map(|row| row.edition_id.clone()),
        );
        edition_ids.retain(|id| self.editions.contains_key(id));

        let edition_identifiers: Vec<EditionIdentifierRow> = self
            .edition_identifiers
            .iter()
            .filter(|row| keys.contains(&row.key) || edition_ids.contains(&row.edition_id))
            .cloned()
            .collect();
        let work_identifiers: Vec<WorkIdentifierRow> = listing
            .work_identifiers()
            .filter_map(|key| {
                self.work_identifiers
                    .get(key)
                    .map(|work_id| WorkIdentifierRow {
                        work_id: work_id.clone(),
                        key: key.clone(),
                    })
            })
            .collect();

        let editions: Vec<EditionRow> = edition_ids
            .iter()
            .filter_map(|id| self.editions.get(id).cloned())
            .collect();
        let mut work_ids: BTreeSet<String> = editions
            .iter()
            .filter_map(|e| self.expressions.get(&e.expression_id))
            .map(|x| x.work_id.clone())
            .collect();
        work_ids.extend(work_identifiers.iter().map(|r| r.work_id.clone()));
        let match_key = listing.work_match_key();
        if !match_key.is_empty() {
            work_ids.extend(
                self.works
                    .values()
                    .filter(|w| w.match_key == match_key && w.kind == listing.work_kind)
                    .map(|w| w.id.clone()),
            );
        }
        let works: Vec<WorkRow> = work_ids
            .iter()
            .filter_map(|id| self.works.get(id).cloned())
            .collect();
        let expressions: Vec<ExpressionRow> = self
            .expressions
            .values()
            .filter(|x| {
                work_ids.contains(&x.work_id) || editions.iter().any(|e| e.expression_id == x.id)
            })
            .cloned()
            .collect();
        let mut overrides = pins;
        overrides.extend(
            self.overrides
                .iter()
                .filter(|o| matches!(o, Override::IsolateWork { work_id } if work_ids.contains(work_id)))
                .cloned(),
        );
        let holding = stored
            .as_ref()
            .and_then(|l| self.holdings.get(&(l.id.clone(), holder.clone())).cloned());
        let credited = self
            .credits
            .iter()
            .filter(|(level, target, _, _)| match level {
                Level::Work => work_ids.contains(target),
                Level::Expression => expressions.iter().any(|x| &x.id == target),
                Level::Edition => edition_ids.contains(target),
            })
            .map(|(level, target, _, _)| (*level, target.clone()))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let series_languages = self
            .series
            .iter()
            .filter(|write| work_ids.contains(&write.work_id))
            .map(|write| (write.work_id.clone(), write.language.clone()))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let works_with_episodes = if listing.is_episode() {
            work_ids
                .iter()
                .filter(|id| {
                    self.works
                        .values()
                        .any(|w| w.parent_work_id.as_deref() == Some(id.as_str()))
                })
                .cloned()
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect()
        } else {
            Vec::new()
        };
        let doubtful_identifiers = works
            .iter()
            .filter(|w| !w.vouched)
            .flat_map(|w| {
                self.doubtful_identifiers_of(&w.id)
                    .into_iter()
                    .map(|key| (w.id.clone(), key))
            })
            .collect();
        let (outside_editions, outside_expressions) = if listing.reported_by == Reporter::Library
            && !stored.as_ref().is_some_and(|row| row.vouched)
        {
            self.outside_only(&editions)
        } else {
            (Vec::new(), Vec::new())
        };
        Snapshot {
            doubtful_identifiers,
            outside_editions,
            outside_expressions,
            listing: stored,
            parent_listing: parent,
            edition_identifiers,
            work_identifiers,
            editions,
            expressions,
            works,
            overrides,
            holding,
            credited,
            series_languages,
            works_with_episodes,
        }
    }

    /// Applies `plan`, checking the constraints the SQL schema enforces.
    ///
    /// # Arguments
    ///
    /// * `plan` - A plan [`resolve`] returned for a snapshot of this catalog.
    ///
    /// # Errors
    ///
    /// Returns [`ApplyError`] when a write would break a constraint; the
    /// catalog may then be partly changed, as a failed batch never is.
    pub fn apply(&mut self, plan: &Plan) -> Result<(), ApplyError> {
        let fail = |what: String| Err(ApplyError(what));
        if let Some(work) = &plan.new_work {
            if self.works.contains_key(&work.id) {
                return fail(format!("work {} exists", work.id));
            }
            if let Some(parent) = &work.parent_work_id {
                if !self.works.contains_key(parent) {
                    return fail(format!("parent work {parent} missing"));
                }
            }
            self.works.insert(work.id.clone(), work.clone());
        }
        if let Some(link) = &plan.work_parent {
            if !self.works.contains_key(&link.parent_work_id) {
                return fail(format!("parent work {} missing", link.parent_work_id));
            }
            // A work with episodes of its own is a show and keeps its place.
            if self
                .works
                .values()
                .any(|w| w.parent_work_id.as_deref() == Some(link.work_id.as_str()))
            {
                return fail(format!("work {} has episodes", link.work_id));
            }
            match self.works.get_mut(&link.work_id) {
                Some(work) if work.parent_work_id.is_none() => {
                    work.parent_work_id = Some(link.parent_work_id.clone());
                }
                Some(_) => return fail(format!("work {} already has a show", link.work_id)),
                None => return fail(format!("work {} missing", link.work_id)),
            }
        }
        if let Some(fill) = &plan.work_match_key {
            match self.works.get_mut(&fill.work_id) {
                Some(work) if work.match_key.is_empty() => {
                    work.match_key = fill.match_key.clone();
                }
                Some(_) => return fail(format!("work {} already has a key", fill.work_id)),
                None => return fail(format!("work {} missing", fill.work_id)),
            }
        }
        if let Some(expression) = &plan.new_expression {
            if !self.works.contains_key(&expression.work_id) {
                return fail(format!("work {} missing", expression.work_id));
            }
            if self
                .expressions
                .insert(expression.id.clone(), expression.clone())
                .is_some()
            {
                return fail(format!("expression {} exists", expression.id));
            }
        }
        if let Some(edition) = &plan.new_edition {
            if !self.expressions.contains_key(&edition.expression_id) {
                return fail(format!("expression {} missing", edition.expression_id));
            }
            if self
                .editions
                .insert(edition.id.clone(), edition.clone())
                .is_some()
            {
                return fail(format!("edition {} exists", edition.id));
            }
        }
        if let Some(update) = &plan.edition_update {
            let Some(current) = self.editions.get_mut(&update.id) else {
                return fail(format!("updated edition {} missing", update.id));
            };
            *current = update.clone();
            if plan.edition_retold {
                self.credits.retain(|(level, target, _, _)| {
                    *level != Level::Edition || *target != update.id
                });
            }
        }
        if let Some(update) = &plan.expression_update {
            let Some(current) = self.expressions.get_mut(&update.id) else {
                return fail(format!("updated expression {} missing", update.id));
            };
            *current = update.clone();
            if plan.expression_retold {
                self.credits.retain(|(level, target, _, _)| {
                    *level != Level::Expression || *target != update.id
                });
            }
        }
        for key in &plan.identifiers_taken {
            self.doubtful_edition_identifiers.retain(|row| {
                let taken = row.key == *key;
                if taken {
                    self.edition_identifiers.remove(row);
                }
                !taken
            });
            if self.doubtful_work_identifiers.remove(key) {
                self.work_identifiers.remove(key);
            }
        }
        for row in &plan.edition_identifiers {
            if !self.editions.contains_key(&row.edition_id) {
                return fail(format!("edition {} missing", row.edition_id));
            }
            if let Some(strong) = row.key.strong_key() {
                let taken = self
                    .edition_identifiers
                    .iter()
                    .any(|r| r.key.strong_key().as_ref() == Some(&strong));
                if taken {
                    return fail(format!("strong identifier {strong:?} taken"));
                }
            }
            if !self.edition_identifiers.insert(row.clone()) {
                return fail(format!("identifier {:?} already on edition", row.key));
            }
            if plan.reported_by == Reporter::Outside {
                self.doubtful_edition_identifiers.insert(row.clone());
            }
        }
        for row in &plan.work_identifiers {
            if !self.works.contains_key(&row.work_id) {
                return fail(format!("work {} missing", row.work_id));
            }
            if self
                .work_identifiers
                .insert(row.key.clone(), row.work_id.clone())
                .is_some()
            {
                return fail(format!("work identifier {:?} taken", row.key));
            }
            if plan.reported_by == Reporter::Outside {
                self.doubtful_work_identifiers.insert(row.key.clone());
            }
        }
        if let Some(confirmed) = &plan.work_confirmed {
            self.confirm(confirmed)?;
        }
        for credit in &plan.credits {
            let row = (
                credit.level,
                credit.target_id.clone(),
                credit.credit.clone(),
                credit.position,
            );
            if !self.credits.contains(&row) {
                self.credits.push(row);
            }
        }
        for entry in &plan.series {
            if !self.series.contains(entry) {
                self.series.push(entry.clone());
            }
        }
        if !self.editions.contains_key(&plan.listing.edition_id) {
            return fail(format!("edition {} missing", plan.listing.edition_id));
        }
        match self.listings.get(&plan.listing.key) {
            Some(row) if plan.listing_is_new || row.id != plan.listing.id => {
                return fail(format!("listing {:?} exists", plan.listing.key));
            }
            None if !plan.listing_is_new => {
                return fail(format!("listing {:?} missing", plan.listing.key));
            }
            Some(_) | None => {}
        }
        self.listings
            .insert(plan.listing.key.clone(), plan.listing.clone());
        if let Some(holding) = &plan.holding {
            let holding_key = (holding.listing_id.clone(), holding.holder.clone());
            if plan.holding_is_new == self.holdings.contains_key(&holding_key) {
                return fail(format!("holding {holding_key:?} newness is wrong"));
            }
            // As the store's update does: a write that reports no access
            // (not a scan) keeps the stored terms, and a new holding without
            // access is available.
            let stored = self.holdings.get(&holding_key);
            let row = match (holding.access, stored) {
                (None, Some(stored)) => HoldingRow {
                    entitlement: stored.entitlement,
                    access: stored.access,
                    ..holding.clone()
                },
                (None, None) => HoldingRow {
                    access: Some(HoldingAccess::Available),
                    ..holding.clone()
                },
                (Some(_), _) => holding.clone(),
            };
            self.holdings.insert(holding_key, row);
        } else if plan.holding_is_new || plan.holding_changed {
            return fail(String::from(
                "a plan without a holding marks one new or changed",
            ));
        }
        for conflict in &plan.conflicts {
            if !self.conflicts.contains(conflict) {
                self.conflicts.push(conflict.clone());
            }
        }
        Ok(())
    }

    /// Resolves `listing` for `holding` and applies the plan.
    ///
    /// # Arguments
    ///
    /// * `listing` - The listing.
    /// * `holding` - Who holds it.
    ///
    /// # Returns
    ///
    /// The applied plan.
    ///
    /// # Errors
    ///
    /// Returns [`ApplyError`] when the plan breaks a constraint.
    pub fn record(
        &mut self,
        listing: &Listing,
        holding: &HoldingDraft,
    ) -> Result<Plan, ApplyError> {
        let snapshot = self.snapshot(listing, &holding.holder);
        if let Some(missing) = snapshot.is_closed() {
            return Err(ApplyError(format!("snapshot misses {missing}")));
        }
        let parent_work_id = snapshot
            .parent_listing
            .as_ref()
            .and_then(|row| snapshot.work_of_edition(&row.edition_id))
            .map(|w| w.id.clone());
        let mut ids = self.ids.clone();
        let plan = resolve(listing, holding, &snapshot, &mut ids);
        self.ids = ids;
        self.apply(&plan)?;
        self.links.push(LinkRecord {
            listing: listing.clone(),
            holding: holding.clone(),
            edition_id: plan.listing.edition_id.clone(),
            link: plan.link,
            work_reason: plan.work_reason,
            parent_work_id,
        });
        Ok(plan)
    }

    /// Resolves a catalog `listing` (nobody holds it) and applies the plan.
    ///
    /// Unlike [`Self::record`], nothing is added to the link log the
    /// fuzzing replay walks, since there is no holding to replay.
    ///
    /// # Returns
    ///
    /// The applied plan.
    ///
    /// # Errors
    ///
    /// Returns [`ApplyError`] when the plan breaks a constraint.
    pub fn record_catalog(&mut self, listing: &Listing) -> Result<Plan, ApplyError> {
        // The snapshot's holding lookup finds nothing for a holder no
        // listing has; the catalog plan ignores it either way.
        let snapshot = self.snapshot(listing, &Holder::Account(String::new()));
        if let Some(missing) = snapshot.is_closed() {
            return Err(ApplyError(format!("snapshot misses {missing}")));
        }
        let mut ids = self.ids.clone();
        let plan = crate::resolve::resolve_catalog(listing, &snapshot, &mut ids);
        self.ids = ids;
        self.apply(&plan)?;
        Ok(plan)
    }

    /// The work an edition realises.
    #[must_use]
    pub fn work_of_edition(&self, edition_id: &str) -> Option<&WorkRow> {
        let edition = self.editions.get(edition_id)?;
        let expression = self.expressions.get(&edition.expression_id)?;
        self.works.get(&expression.work_id)
    }
}
