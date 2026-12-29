//! Fuzz input decoding and the oracle the `library_resolve` target checks.
//!
//! [`run_case`] turns arbitrary bytes into a sequence of plugin-reported
//! listings drawn from small pools (so identifiers, titles and authors
//! collide often), records each one into a [`MemoryCatalog`], and checks
//! the resolver's invariants after every step:
//!
//! - one strong identifier never maps to two editions, and no edition holds
//!   two values of one strong scheme in one marketplace;
//! - a weak identifier alone never joins an edition of another media kind,
//!   work kind or an incompatible expression;
//! - strong identifiers that name different editions never merge them;
//!   the listing reaches one and the conflict is recorded;
//! - a work found by identifier or matcher has the listing's kind, and an
//!   episode matched by text shares its parent show, while a book or a show
//!   never matches an episode by text, and no work becomes its own parent;
//! - a catalog listing (recorded with no holding) never gains a holding
//!   and never announces a holding or its own new link;
//! - resolving the same input twice changes nothing.
//!
//! [`run_reporters_case`] replays the same bytes with some listings as
//! outside word ([`Reporter::Outside`]) and checks that:
//!
//! - outside word changes no work, identifier, credit or series the library
//!   vouches for;
//! - two of the library's own listings only share a vouched work when what
//!   the library itself said ties them (one product, a shared identifier,
//!   or the same title and authors).
//!
//! The fuzz target and the replay test in `tests/fuzz_corpus.rs` call both
//! functions, so a corpus file replays exactly what the fuzzer ran.

use std::collections::{BTreeMap, BTreeSet};

use crate::kinds::{
    Abridgement, CreditRole, Entitlement, ExpressionKind, HoldingAccess, IdentifierScheme, Level,
    MediaKind, Strength, WorkKind,
};
use crate::listing::{
    DraftStoreId, Holder, HoldingDraft, Listing, ListingDraft, Reporter, StoreEntityKind,
};
use crate::memory::MemoryCatalog;
use crate::model::{Conflict, LinkReason, ListingRow, Plan, WorkReason, WorkRow};

/// Most listings decoded from one input.
const MAX_LISTINGS: usize = 64;

/// Reads bytes off the front of a fuzz input, yielding zero once it is spent.
struct Cursor<'a> {
    /// The bytes not yet read.
    rest: &'a [u8],
}

impl Cursor<'_> {
    /// The next byte, or 0 when the input is spent.
    fn byte(&mut self) -> u8 {
        match self.rest.split_first() {
            Some((first, rest)) => {
                self.rest = rest;
                *first
            }
            None => 0,
        }
    }

    /// The next `len` bytes as lossy UTF-8.
    fn text(&mut self, len: usize) -> String {
        let take = len.min(self.rest.len());
        let (head, rest) = self.rest.split_at(take);
        self.rest = rest;
        String::from_utf8_lossy(head).into_owned()
    }

    /// One of `pool`, chosen by the next byte.
    fn pick<T: Clone>(&mut self, pool: &[T]) -> T {
        let i = usize::from(self.byte()) % pool.len();
        pool[i].clone()
    }
}

/// Titles listings share, so the work matcher sees collisions.
const TITLES: &[&str] = &[
    "Dune",
    "dune",
    "Dune (Unabridged)",
    "Trailer",
    "Les Misérables",
    "The Hobbit: There and Back Again",
];
/// Author names, including spellings that clean to the same key.
const AUTHORS: &[&str] = &[
    "Frank Herbert",
    "frank  herbert",
    "J.R.R. Tolkien",
    "Victor Hugo",
];
/// Narrator names.
const NARRATORS: &[&str] = &["Scott Brick", "Simon Vance", "Andy Serkis"];
/// ISBNs; the first two normalise to the same ISBN-13.
const ISBNS: &[&str] = &[
    "9780140449136",
    "0-14-044913-2",
    "9780261103344",
    "978 0 00 000000 2",
];
/// ASINs; the first two normalise to the same value.
const ASINS: &[&str] = &["B001", "b001", "B002", "B003"];
/// OpenLibrary edition ids.
const OL_EDITIONS: &[&str] = &["OL1M", "OL2M"];
/// OpenLibrary work ids.
const OL_WORKS: &[&str] = &["OL1W", "OL2W"];
/// Hardcover book ids.
const HC_BOOKS: &[&str] = &["101", "102"];
/// Hardcover edition ids.
const HC_EDITIONS: &[&str] = &["201", "202"];
/// Global catalog edition ids; the first two normalise to the same value.
const CATALOG_EDITIONS: &[&str] = &["E00000000000000000000000001", "e00000000000000000000000001"];
/// Global catalog work ids, and one too short to be one.
const CATALOG_WORKS: &[&str] = &["W00000000000000000000000001", "W1"];
/// Source ids; the first two normalise to the same value, the last is
/// refused for its reserved label.
const SOURCE_IDS: &[&str] = &["librivox:47", " librivox: 47", "shop:A1", "isbn:1"];
/// Product ids, shared across plugins and marketplaces.
const PRODUCTS: &[&str] = &["P1", "P2", "P3", "P4", "P5", "P6", "SHOW1", "SHOW2"];
/// Languages, including a spelling that differs only by case.
const LANGUAGES: &[Option<&str>] = &[None, Some("en"), Some("de"), Some("EN")];

/// Decodes one listing and its holder from the cursor.
///
/// # Returns
///
/// The listing, its holder, and whether it is recorded as a catalog
/// listing (no holding) instead of a held one.
fn decode(cursor: &mut Cursor<'_>) -> (ListingDraft, HoldingDraft, bool) {
    let flags = cursor.byte();
    let raw_text = flags & 0b100 != 0;
    let catalog = flags & 0b100_0000 != 0;
    let work_kind = cursor.pick(WorkKind::ALL);
    let expression_kind = cursor.pick(ExpressionKind::ALL);
    let media_kind = cursor.pick(MediaKind::ALL);
    let abridgement = cursor.pick(Abridgement::ALL);
    let language = cursor.pick(LANGUAGES).map(str::to_string);
    let title = if raw_text {
        let len = usize::from(cursor.byte() % 32);
        cursor.text(len)
    } else {
        cursor.pick(TITLES).to_string()
    };
    let authors = cursor.byte();
    let narrators = cursor.byte();
    let mut credits = Vec::new();
    for (bit, name) in AUTHORS.iter().enumerate() {
        if authors & (1 << bit) != 0 {
            credits.push(((*name).to_string(), CreditRole::Author, None));
        }
    }
    if raw_text && authors & 0x80 != 0 {
        let len = usize::from(cursor.byte() % 16);
        credits.push((cursor.text(len), CreditRole::Author, None));
    }
    for (bit, name) in NARRATORS.iter().enumerate() {
        if narrators & (1 << bit) != 0 {
            credits.push(((*name).to_string(), CreditRole::Narrator, None));
        }
    }
    let mut identifiers = Vec::new();
    for _ in 0..cursor.byte() % 5 {
        let scheme = cursor.pick(IdentifierScheme::ALL);
        let value = match scheme {
            IdentifierScheme::Isbn => cursor.pick(ISBNS),
            IdentifierScheme::Asin => cursor.pick(ASINS),
            IdentifierScheme::OpenLibraryEdition => cursor.pick(OL_EDITIONS),
            IdentifierScheme::OpenLibraryWork => cursor.pick(OL_WORKS),
            IdentifierScheme::HardcoverBook => cursor.pick(HC_BOOKS),
            IdentifierScheme::HardcoverEdition => cursor.pick(HC_EDITIONS),
            IdentifierScheme::CatalogEdition => cursor.pick(CATALOG_EDITIONS),
            IdentifierScheme::CatalogWork => cursor.pick(CATALOG_WORKS),
            IdentifierScheme::SourceEdition | IdentifierScheme::SourceWork => {
                cursor.pick(SOURCE_IDS)
            }
        };
        let marketplace = cursor.pick(&[None, Some("us"), Some("uk")]);
        identifiers.push((scheme, value.to_string(), marketplace.map(str::to_string)));
    }
    // Store ids for some credits, from a small set so two listings share
    // one; an id may name a credit the draft lacks, or be blank.
    let mut store_ids = Vec::new();
    for _ in 0..cursor.byte() % 4 {
        let kind = cursor.pick(&[
            Some(StoreEntityKind::Contributor),
            Some(StoreEntityKind::Series),
        ]);
        let name = cursor.pick(AUTHORS).to_string();
        let value = cursor.pick(&["AU1", "AU2", " ", "SER1"]).to_string();
        store_ids.push(DraftStoreId { kind, name, value });
    }
    let draft = ListingDraft {
        reported_by: Reporter::Library,
        plugin_key: if flags & 1 == 0 { "audible" } else { "libro" }.to_string(),
        marketplace: Some(if flags & 0b10 == 0 { "us" } else { "uk" }.to_string()),
        product_id: cursor.pick(PRODUCTS).to_string(),
        work_kind: Some(work_kind),
        expression_kind: Some(expression_kind),
        media_kind: Some(media_kind),
        language,
        abridgement: Some(abridgement),
        title,
        subtitle: None,
        published_at: (flags & 0b1000 != 0).then(|| "2020-01-01T00:00:00Z".to_string()),
        duration_minutes: (flags & 0b1_0000 != 0).then_some(600),
        categories: None,
        identifiers,
        credits,
        series: Vec::new(),
        store_ids,
        parent_product_id: Some(cursor.pick(&["SHOW1", "SHOW2", ""]).to_string()),
    };
    let holding = HoldingDraft {
        holder: cursor.pick(&[
            Holder::Account("a1".into()),
            Holder::Account("a2".into()),
            Holder::Node("n1".into()),
            Holder::Patron(1),
        ]),
        entitlement: Entitlement::Purchase,
        access: Some(HoldingAccess::Available),
        purchased_at: None,
    };
    (draft, holding, catalog)
}

/// Checks the catalog's invariants after the latest held link.
///
/// # Errors
///
/// Returns a description of the first broken invariant.
fn check(catalog: &MemoryCatalog) -> Result<(), String> {
    let strong = check_identifiers(catalog)?;
    check_last_link(catalog, &strong)
}

/// Checks that each strong identifier names one edition and an edition
/// holds one value per scheme and marketplace.
///
/// # Returns
///
/// Each strong identifier and the edition it names.
///
/// # Errors
///
/// Returns a description of the first broken invariant.
fn check_identifiers(catalog: &MemoryCatalog) -> Result<StrongOwners, String> {
    // Strong identifiers: one edition each, one value per scheme and
    // marketplace on an edition.
    let mut strong = StrongOwners::new();
    let mut per_edition = std::collections::BTreeMap::new();
    for row in &catalog.edition_identifiers {
        if row.key.strength() != Strength::Strong {
            continue;
        }
        if let Some(other) = strong.insert(row.key.clone(), row.edition_id.clone()) {
            return Err(format!(
                "{:?} is on {other} and {}",
                row.key, row.edition_id
            ));
        }
        let slot = (
            row.edition_id.clone(),
            row.key.scheme,
            row.key.marketplace.clone(),
        );
        if let Some(other) = per_edition.insert(slot, row.key.value.clone()) {
            return Err(format!(
                "edition {} holds {other} and {} for {:?}",
                row.edition_id, row.key.value, row.key.scheme
            ));
        }
    }

    Ok(strong)
}

/// Each strong identifier and the edition id it names.
type StrongOwners = std::collections::BTreeMap<crate::identifiers::IdentifierKey, String>;

/// Checks how the most recently recorded held listing was placed.
///
/// Only valid straight after that listing is recorded: a later catalog
/// listing can add identifiers that the placement checks would misread.
///
/// # Arguments
///
/// * `catalog` - The in-memory catalog.
/// * `strong` - What [`check_identifiers`] returned for it.
///
/// # Errors
///
/// Returns a description of the first broken invariant.
fn check_last_link(catalog: &MemoryCatalog, strong: &StrongOwners) -> Result<(), String> {
    match catalog.links.last() {
        Some(last) => check_link(catalog, strong, last),
        None => Ok(()),
    }
}

/// Checks how the listing `last` describes was placed, against the shared
/// identifiers and the kinds of the rows it reached.
///
/// Only valid straight after that listing is recorded, held or as a
/// catalog listing.
///
/// # Arguments
///
/// * `catalog` - The in-memory catalog.
/// * `strong` - What [`check_identifiers`] returned for it.
/// * `last` - The placement: the listing, its edition, link and work
///   reason, and its show's work when it is an episode.
///
/// # Errors
///
/// Returns a description of the first broken invariant.
fn check_link(
    catalog: &MemoryCatalog,
    strong: &StrongOwners,
    last: &crate::memory::LinkRecord,
) -> Result<(), String> {
    let listing = &last.listing;
    let edition = catalog
        .editions
        .get(&last.edition_id)
        .ok_or_else(|| format!("edition {} missing", last.edition_id))?;
    let expression = catalog
        .expressions
        .get(&edition.expression_id)
        .ok_or_else(|| format!("expression {} missing", edition.expression_id))?;
    let work = catalog
        .works
        .get(&expression.work_id)
        .ok_or_else(|| format!("work {} missing", expression.work_id))?;

    match last.link {
        LinkReason::WeakIdentifier => {
            if edition.media_kind != listing.media_kind || work.kind != listing.work_kind {
                return Err(format!(
                    "weak identifier joined {} across kinds",
                    edition.id
                ));
            }
            let compatible = expression.kind == listing.expression_kind
                && expression.language.is_some()
                && expression.language == listing.language
                && expression.abridgement != Abridgement::Unknown
                && expression.abridgement == listing.abridgement
                && expression.credit_key == listing.expression_credit_key();
            if !compatible {
                return Err(format!(
                    "weak identifier joined incompatible {}",
                    expression.id
                ));
            }
        }
        LinkReason::New => {
            if edition.media_kind != listing.media_kind {
                return Err(format!(
                    "new edition {} has the wrong media kind",
                    edition.id
                ));
            }
            match last.work_reason {
                Some(WorkReason::Identifier | WorkReason::Matcher)
                    if work.kind != listing.work_kind =>
                {
                    return Err(format!("joined work {} of another kind", work.id));
                }
                Some(WorkReason::Matcher)
                    if listing.is_episode()
                        && (last.parent_work_id.is_none()
                            || work.parent_work_id != last.parent_work_id) =>
                {
                    return Err(format!("episode matched work {} of another show", work.id));
                }
                Some(WorkReason::Matcher)
                    if !listing.is_episode() && work.parent_work_id.is_some() =>
                {
                    return Err(format!("book or show matched episode work {}", work.id));
                }
                Some(WorkReason::Identifier | WorkReason::Matcher | WorkReason::New) | None => {}
            }
        }
        LinkReason::Pinned | LinkReason::Listing | LinkReason::StrongIdentifier => {}
    }

    // A work is never its own parent: an episode never becomes its show.
    if work.parent_work_id.as_deref() == Some(work.id.as_str()) {
        return Err(format!("work {} became its own parent", work.id));
    }

    // Strong identifiers naming another edition: never merged, always recorded.
    for key in listing
        .edition_identifiers()
        .filter(|key| key.strength() == Strength::Strong)
    {
        let Some(owner) = strong.get(key) else {
            continue;
        };
        if *owner == last.edition_id {
            continue;
        }
        let recorded = catalog.conflicts.iter().any(|c| match c {
            Conflict::StrongIdentifiers { edition_ids } => {
                edition_ids.contains(owner) && edition_ids.contains(&last.edition_id)
            }
            Conflict::WorkIdentifiers { .. }
            | Conflict::AmbiguousWork { .. }
            | Conflict::WorkKindMismatch { .. } => false,
        });
        if !recorded {
            return Err(format!(
                "{key:?} names {owner}, not {}, unrecorded",
                last.edition_id
            ));
        }
    }
    Ok(())
}

/// Resolves the listings `data` decodes to and checks every invariant.
///
/// # Arguments
///
/// * `data` - Arbitrary bytes: a fuzz input or a corpus file.
///
/// # Returns
///
/// The number of listings recorded.
///
/// # Errors
///
/// Returns a description of the first broken invariant.
pub fn run_case(data: &[u8]) -> Result<usize, String> {
    let mut cursor = Cursor { rest: data };
    let mut catalog = MemoryCatalog::default();
    let mut recorded = 0usize;
    while !cursor.rest.is_empty() && recorded < MAX_LISTINGS {
        let (draft, holding, as_catalog) = decode(&mut cursor);
        let Ok(listing) = Listing::from_draft(&draft) else {
            continue;
        };
        if as_catalog {
            // A catalog listing is placed exactly where a scan holding it
            // would be: the held plan on the same rows is the oracle, and
            // the replay below checks held placements against the shared
            // identifiers. It also holds nothing, never announces a holding
            // or its own new link, keeps every invariant and changes nothing
            // when seen again.
            let (held, parent_work_id) = {
                let snapshot = catalog.snapshot(&listing, &holding.holder);
                let parent_work_id = snapshot
                    .parent_listing
                    .as_ref()
                    .and_then(|row| snapshot.work_of_edition(&row.edition_id))
                    .map(|w| w.id.clone());
                let mut ids = catalog.ids.clone();
                (
                    crate::resolve::resolve(&listing, &holding, &snapshot, &mut ids),
                    parent_work_id,
                )
            };
            let plan = catalog
                .record_catalog(&listing)
                .map_err(|err| err.to_string())?;
            let placement = |p: &crate::model::Plan| {
                (
                    p.listing.id.clone(),
                    p.listing.edition_id.clone(),
                    p.link,
                    p.work_reason,
                    p.new_work.as_ref().map(|w| w.id.clone()),
                    p.new_expression.as_ref().map(|e| e.id.clone()),
                    p.new_edition.as_ref().map(|e| e.id.clone()),
                )
            };
            if placement(&plan) != placement(&held) {
                return Err(format!(
                    "catalog listing {:?} placed as {:?}, a held scan as {:?}",
                    listing.key,
                    placement(&plan),
                    placement(&held)
                ));
            }
            let announced = plan.events.iter().any(|e| match e {
                crate::model::Event::HoldingAdded { .. }
                | crate::model::Event::HoldingAccessChanged { .. } => true,
                crate::model::Event::EditionLinked { .. } => plan.listing_is_new,
                crate::model::Event::EditionUpdated { .. } => false,
            });
            if plan.holding.is_some() || plan.holding_is_new || announced {
                return Err(format!(
                    "catalog listing {:?} held or announced {plan:?}",
                    listing.key
                ));
            }
            // The placement itself is checked like a held one's, against
            // the shared identifiers and the kinds of the rows it reached.
            let strong = check_identifiers(&catalog)?;
            check_link(
                &catalog,
                &strong,
                &crate::memory::LinkRecord {
                    listing: listing.clone(),
                    holding: holding.clone(),
                    edition_id: plan.listing.edition_id.clone(),
                    link: plan.link,
                    work_reason: plan.work_reason,
                    parent_work_id,
                },
            )?;
            let again = catalog
                .record_catalog(&listing)
                .map_err(|err| err.to_string())?;
            if !again.is_noop() {
                return Err(format!(
                    "resolving catalog {:?} twice changed {again:?}",
                    listing.key
                ));
            }
            recorded += 1;
            continue;
        }
        catalog
            .record(&listing, &holding)
            .map_err(|err| err.to_string())?;
        check(&catalog)?;
        let again = catalog
            .record(&listing, &holding)
            .map_err(|err| err.to_string())?;
        if !again.is_noop() {
            return Err(format!(
                "resolving {:?} twice changed {again:?}",
                listing.key
            ));
        }
        recorded += 1;
    }
    // Every earlier listing still resolves to a plan that changes nothing,
    // except for two fills that later listings can make possible: an
    // episode recorded before its show gains the show, and a work stored
    // without a matcher key gains the listing's key once no other work
    // holds it (another work moving under a show frees it). Each happens
    // once; the rescan after that changes nothing.
    for link in catalog.links.clone() {
        let mut plan = catalog
            .record(&link.listing, &link.holding)
            .map_err(|err| err.to_string())?;
        let only_late_fill = (plan.work_parent.is_some() || plan.work_match_key.is_some())
            && Plan {
                work_parent: None,
                work_match_key: None,
                ..plan.clone()
            }
            .is_noop();
        if only_late_fill {
            plan = catalog
                .record(&link.listing, &link.holding)
                .map_err(|err| err.to_string())?;
        }
        if !plan.is_noop() {
            return Err(format!(
                "rescanning {:?} changed {plan:?}",
                link.listing.key
            ));
        }
    }
    Ok(recorded)
}

/// The rows of a [`MemoryCatalog`] the library vouches for, compared before
/// and after outside word is recorded.
#[derive(Debug, PartialEq)]
struct VouchedRows {
    /// Vouched works, by id.
    works: Vec<WorkRow>,
    /// Vouched listings.
    listings: Vec<ListingRow>,
    /// The editions, expressions, identifiers, credits and series of the
    /// vouched works, as text, for the rows that were there before.
    parts: BTreeSet<String>,
}

/// Reads [`VouchedRows`], with the parts of the works in `works` only.
fn vouched_rows(catalog: &MemoryCatalog) -> VouchedRows {
    let works: Vec<WorkRow> = catalog
        .works
        .values()
        .filter(|w| w.vouched)
        .cloned()
        .collect();
    let of_works = |id: &str| works.iter().any(|w| w.id == id);
    let expression = |id: &str| {
        catalog
            .expressions
            .get(id)
            .is_some_and(|x| of_works(&x.work_id))
    };
    let edition = |id: &str| {
        catalog
            .editions
            .get(id)
            .is_some_and(|e| expression(&e.expression_id))
    };
    let mut parts = BTreeSet::new();
    parts.extend(
        catalog
            .edition_identifiers
            .iter()
            .filter(|r| edition(&r.edition_id))
            .map(|r| format!("{r:?}")),
    );
    parts.extend(
        catalog
            .work_identifiers
            .iter()
            .filter(|(_, w)| of_works(w))
            .map(|r| format!("{r:?}")),
    );
    parts.extend(
        catalog
            .credits
            .iter()
            .filter(|(level, target, _, _)| match level {
                Level::Work => of_works(target),
                Level::Expression => expression(target),
                Level::Edition => edition(target),
            })
            .map(|r| format!("{r:?}")),
    );
    parts.extend(
        catalog
            .series
            .iter()
            .filter(|write| of_works(&write.work_id))
            .map(|r| format!("{r:?}")),
    );
    VouchedRows {
        works,
        listings: catalog
            .listings
            .values()
            .filter(|l| l.vouched)
            .cloned()
            .collect(),
        parts,
    }
}

/// Whether what the library itself said about `a` and `b` ties them: one
/// product, a shared identifier, or the same title and authors.
fn tied(a: &Listing, b: &Listing) -> bool {
    a.key == b.key
        || a.identifiers.iter().any(|key| b.identifiers.contains(key))
        || (a.work_kind == b.work_kind
            && !a.work_match_key().is_empty()
            && a.work_match_key() == b.work_match_key())
}

/// Checks that no two of the library's own listings share a confirmed work
/// only because outside word said so.
///
/// `said` is every listing the library reported; the oracle joins them by
/// [`tied`] alone, so it never looks at a stored row outside word wrote.
fn check_vouched(catalog: &MemoryCatalog, said: &[Listing]) -> Result<(), String> {
    let mut group: Vec<usize> = (0..said.len()).collect();
    for i in 0..said.len() {
        for j in 0..i {
            if tied(&said[i], &said[j]) && group[i] != group[j] {
                let (from, to) = (group[i], group[j]);
                for g in &mut group {
                    if *g == from {
                        *g = to;
                    }
                }
            }
        }
    }
    let mut work_group: BTreeMap<String, usize> = BTreeMap::new();
    for row in catalog.listings.values().filter(|l| l.vouched) {
        let Some(work) = catalog
            .editions
            .get(&row.edition_id)
            .and_then(|e| catalog.expressions.get(&e.expression_id))
            .and_then(|x| catalog.works.get(&x.work_id))
            .filter(|w| w.vouched)
        else {
            continue;
        };
        let Some(index) = said.iter().position(|l| l.key == row.key) else {
            return Err(format!("{:?} is vouched but was never said", row.key));
        };
        if *work_group.entry(work.id.clone()).or_insert(group[index]) != group[index] {
            return Err(format!(
                "outside word put {:?} on the library's work {}",
                row.key, work.id
            ));
        }
    }
    Ok(())
}

/// The listings `data` decodes to, some of them as outside word: every byte
/// before a listing also says who reports it. The store's own tests replay
/// them, so its SQL is held to what the resolver does in memory.
///
/// # Arguments
///
/// * `data` - Arbitrary bytes: a fuzz input or a corpus file.
///
/// # Returns
///
/// Each listing with its holding, `None` for a catalog listing.
#[must_use]
pub fn reported_listings(data: &[u8]) -> Vec<(Listing, Option<HoldingDraft>)> {
    let mut cursor = Cursor { rest: data };
    let mut out = Vec::new();
    while !cursor.rest.is_empty() && out.len() < MAX_LISTINGS {
        let outside = cursor
            .rest
            .first()
            .is_some_and(|byte| byte.count_ones() % 2 == 1);
        let (mut draft, holding, as_catalog) = decode(&mut cursor);
        if outside {
            draft.reported_by = Reporter::Outside;
        }
        if let Ok(listing) = Listing::from_draft(&draft) {
            out.push((listing, (!as_catalog).then_some(holding)));
        }
    }
    out
}

/// Resolves the listings `data` decodes to, some of them as outside word,
/// and checks that outside word never decides what the library believes.
///
/// # Arguments
///
/// * `data` - Arbitrary bytes, read by [`reported_listings`].
///
/// # Returns
///
/// The number of listings recorded.
///
/// # Errors
///
/// Returns a description of the first broken invariant.
pub fn run_reporters_case(data: &[u8]) -> Result<usize, String> {
    let mut catalog = MemoryCatalog::default();
    let mut said = Vec::new();
    let mut recorded = 0usize;
    for (listing, holding) in reported_listings(data) {
        let outside = listing.reported_by == Reporter::Outside;
        let before = outside.then(|| vouched_rows(&catalog));
        let plan = match &holding {
            Some(holding) => catalog.record(&listing, holding),
            None => catalog.record_catalog(&listing),
        }
        .map_err(|err| err.to_string())?;
        if let Some(before) = before {
            let after = vouched_rows(&catalog);
            if after != before {
                return Err(format!(
                    "outside word for {:?} changed {before:?} into {after:?}",
                    listing.key
                ));
            }
        } else {
            said.push(listing.clone());
            if !plan.listing.vouched {
                return Err(format!("the library's {:?} is not vouched", listing.key));
            }
        }
        check_identifiers(&catalog)?;
        check_vouched(&catalog, &said)?;
        recorded += 1;
    }
    Ok(recorded)
}
