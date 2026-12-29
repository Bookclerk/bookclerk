//! Sample data for the hosted demo's library.
//!
//! A demo visitor lands in a library of their own, as its Owner. An empty
//! library shows little of what Bookclerk does with more than one person, so
//! before bookclerkd starts, the demo image runs this crate's binary once to
//! add a second library user, Sam, who:
//!
//! - has an account at each storefront the image ships (Audible, Libro.fm,
//!   Chirp and GraphicAudio), with well-known audiobooks from each already in
//!   the library;
//! - keeps a wishlist;
//! - owns a branch, "sams-nas", that shared part of its catalog and then
//!   went offline (its last heartbeat is days old).
//!
//! Both have been listening ([`listening::seed_listening`]), so Stats has
//! something to count and Discover something to go by.
//!
//! It also adds the visitor's own Owner account ([`seed_visitor`]); the
//! bake then queues the visitor's Discover fetch ([`queue_visitor_fetch`]),
//! so a baked image already holds the visitor's shelves and a container
//! only has to sign the visitor in.
//!
//! The titles are real audiobooks. Before seeding, the binary looks each one
//! up in its storefront's public catalog through the storefront plugin, the
//! search Discover uses, then fetches the matched title's full record (the
//! details call title dialogs use), and the seed writes the record the store
//! returned:
//! its product id, cover art, description and the rest, as a scan and
//! enrichment would. A title whose lookup fails (store unreachable, no
//! confident match) keeps the fields listed here under a made-up product id
//! prefixed `demo-`, so the demo still starts without the stores.
//!
//! Everything is written through the library store and the branch catalog
//! code the daemon uses, never raw SQL, so the seed follows the schema of
//! the commit it is built from. Nothing here signs in: Sam has no password
//! and no claim ticket, the visitor's only password is the public one the
//! bake passes in [`VISITOR_PASSWORD_ENV`] and it gets no ticket or
//! session, the store accounts
//! hold no tokens, and the branch's credential keys are placeholders that
//! never verify a signature.

pub mod covers;
pub mod listening;
pub mod pages;

use anyhow::{bail, Context};
use bookclerk_control_plane::{
    accept_catalog_batch, begin_catalog, default_instance_for_key, ensure_hand_managed,
    ensure_plugin_deployment, load_deployment_for_node, load_instance_config,
    load_observability_settings, parse_setting_text, replace_instance_config,
    replace_observability_settings, replace_plugin_deployment, require_plugin_schema, set_setting,
    CatalogAccept, CatalogBegin, ConfigActor, DeploymentReplace, DesiredState,
    InstanceConfigReplace, ObservabilityReplace,
};
use bookclerk_library::entities::{node_credentials, nodes};
use bookclerk_library::EditionEnrichment;
use bookclerk_library::{
    AcquireStatus, DiscoverSubject, EnqueueJobSpec, EnqueueOutcome, JobKind, JobPayload,
    JobTrigger, LibraryStore, ListingDetail, NewBook, NewTitleRequest, NewTitleRequestSource,
    Reporter, RequestStatus, UserRole,
};
use bookclerk_node_proto::{CatalogFile, CatalogMetadata, CatalogTitle};
use bookclerk_resolve::ListingKey;
use bookclerk_source::CatalogHit;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use chrono::{DateTime, Duration, Utc};
use sea_orm::{ActiveModelTrait, ActiveValue::Set, ColumnTrait, EntityTrait, QueryFilter};

/// Login name of the sample library user. A library that has it, and no
/// [`PENDING_RECORDS`] file beside it, is fully seeded.
pub const SAMPLE_LOGIN: &str = "sam";

/// Display name of the sample library user.
const SAMPLE_NAME: &str = "Sam Rivera";

/// Login name of the demo visitor, the library's Owner. The Worker signs
/// each visitor in as this user (`tools/demo/src/lifecycle.ts`).
pub const VISITOR_LOGIN: &str = "demo";

/// Display name of the demo visitor.
pub const VISITOR_NAME: &str = "Demo visitor";

/// The environment variable that carries the demo visitor's password to the
/// seed. The bake (`packaging/demo/bake-seed.sh`) sets it for the seed run
/// only; without it the seed adds no visitor and the Worker bootstraps the
/// Owner at boot instead.
///
/// The password is public: the demo banner shows it so the visitor can
/// elevate in Settings, and the Worker refuses every password sign-in
/// route. The bake's value must match `VISITOR_PASSWORD` in
/// `tools/demo/src/lifecycle.ts` (a test reads both files).
pub const VISITOR_PASSWORD_ENV: &str = "BOOKCLERK_DEMO_VISITOR_PASSWORD";

/// A storefront the demo image ships, by its plugin id (`plugin.toml` `id`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Storefront {
    /// Plugin id the host enrolls the storefront under (its alias).
    pub id: &'static str,
    /// Name shown on Sam's account for it.
    pub label: &'static str,
}

/// Audible.
const AUDIBLE: Storefront = Storefront {
    id: "audible",
    label: "Sam's Audible",
};
/// Libro.fm.
const LIBRO: Storefront = Storefront {
    id: "libro",
    label: "Sam's Libro.fm",
};
/// Chirp.
const CHIRP: Storefront = Storefront {
    id: "chirp",
    label: "Sam's Chirp",
};
/// GraphicAudio.
const GRAPHIC_AUDIO: Storefront = Storefront {
    id: "graphicaudio",
    label: "Sam's GraphicAudio",
};

/// Every storefront Sam has an account at, in the order the accounts are added.
pub const STOREFRONTS: [Storefront; 4] = [AUDIBLE, LIBRO, CHIRP, GRAPHIC_AUDIO];

/// The observability store's manifest id. Only the bake enables it (the
/// Worker does not: without [`STORE_SETTINGS`] it would wait for a bucket
/// the demo has no destination for), so a demo built without it runs as
/// before.
pub const OBSERVABILITY_STORE: &str = "store";

/// Settings the demo's store runs with, sized for a 1 GiB container that
/// lives 30 minutes: records stay in memory (the demo has no storage
/// destination, so acquire stays impossible), 8 MiB per signal, no file
/// cache, and a query holds at most 32 MiB of records.
pub const STORE_SETTINGS: [(&str, &str); 4] = [
    ("memory_only", "true"),
    ("memory_mib", "8"),
    ("cache_mib", "0"),
    ("query_memory_mib", "32"),
];

/// Account id of each of Sam's store accounts. `example.com` is reserved, so
/// it names no real person.
const SAMPLE_ACCOUNT: &str = "sam@example.com";

/// Node id of Sam's offline branch.
pub const SAMPLE_BRANCH: &str = "sams-nas";

/// How long ago Sam's branch last checked in, so every view shows it offline.
const BRANCH_SILENT_FOR: Duration = Duration::days(3);

/// One sample title: a real audiobook, with the fields used when its
/// storefront record cannot be fetched.
struct SampleTitle {
    /// Storefront the title was bought from.
    store: Storefront,
    /// Key of the title's [`StoreRecords`] entry, and its product id when the
    /// record is missing; prefixed `demo-` so it never matches a real
    /// storefront id.
    product_id: &'static str,
    /// Title of the work.
    title: &'static str,
    /// Author, as the storefront would list it.
    author: &'static str,
    /// Narrators, comma separated.
    narrators: &'static str,
    /// Series name and position, when the work is part of one.
    series: Option<(&'static str, &'static str)>,
    /// Running time in minutes, rounded.
    minutes: i64,
}

/// Titles already in the library from Sam's store accounts.
const LIBRARY: &[SampleTitle] = &[
    SampleTitle {
        store: AUDIBLE,
        product_id: "demo-project-hail-mary",
        title: "Project Hail Mary",
        author: "Andy Weir",
        narrators: "Ray Porter",
        series: None,
        minutes: 970,
    },
    SampleTitle {
        store: AUDIBLE,
        product_id: "demo-dune",
        title: "Dune",
        author: "Frank Herbert",
        narrators: "Scott Brick, Orlagh Cassidy, Euan Morton, Simon Vance, Ilyana Kadushin",
        series: Some(("Dune", "1")),
        minutes: 1262,
    },
    SampleTitle {
        store: AUDIBLE,
        product_id: "demo-the-way-of-kings",
        title: "The Way of Kings",
        author: "Brandon Sanderson",
        narrators: "Michael Kramer, Kate Reading",
        series: Some(("The Stormlight Archive", "1")),
        minutes: 2733,
    },
    SampleTitle {
        store: LIBRO,
        product_id: "demo-lessons-in-chemistry",
        title: "Lessons in Chemistry",
        author: "Bonnie Garmus",
        narrators: "Miranda Raison",
        series: None,
        minutes: 715,
    },
    SampleTitle {
        store: LIBRO,
        product_id: "demo-tomorrow-and-tomorrow",
        title: "Tomorrow, and Tomorrow, and Tomorrow",
        author: "Gabrielle Zevin",
        narrators: "Jennifer Kim, Julian Cihi",
        series: None,
        minutes: 824,
    },
    SampleTitle {
        store: LIBRO,
        product_id: "demo-the-midnight-library",
        title: "The Midnight Library",
        author: "Matt Haig",
        narrators: "Carey Mulligan",
        series: None,
        minutes: 530,
    },
    SampleTitle {
        store: CHIRP,
        product_id: "demo-where-the-crawdads-sing",
        title: "Where the Crawdads Sing",
        author: "Delia Owens",
        narrators: "Cassandra Campbell",
        series: None,
        minutes: 732,
    },
    SampleTitle {
        store: CHIRP,
        product_id: "demo-the-silent-patient",
        title: "The Silent Patient",
        author: "Alex Michaelides",
        narrators: "Jack Hawkins, Louise Brealey",
        series: None,
        minutes: 523,
    },
    SampleTitle {
        store: GRAPHIC_AUDIO,
        product_id: "demo-mistborn-1-part-1",
        title: "Mistborn: The Final Empire (1 of 3)",
        author: "Brandon Sanderson",
        narrators: "A full cast",
        series: Some(("Mistborn", "1")),
        minutes: 390,
    },
    SampleTitle {
        store: GRAPHIC_AUDIO,
        product_id: "demo-mistborn-1-part-2",
        title: "Mistborn: The Final Empire (2 of 3)",
        author: "Brandon Sanderson",
        narrators: "A full cast",
        series: Some(("Mistborn", "1")),
        minutes: 390,
    },
    SampleTitle {
        store: AUDIBLE,
        product_id: "demo-the-martian",
        title: "The Martian",
        author: "Andy Weir",
        narrators: "Wil Wheaton",
        series: None,
        minutes: 659,
    },
    SampleTitle {
        store: AUDIBLE,
        product_id: "demo-children-of-time",
        title: "Children of Time",
        author: "Adrian Tchaikovsky",
        narrators: "Mel Hudson",
        series: Some(("Children of Time", "1")),
        minutes: 991,
    },
    SampleTitle {
        store: AUDIBLE,
        product_id: "demo-enders-game",
        title: "Ender's Game",
        author: "Orson Scott Card",
        narrators: "Stefan Rudnicki, Harlan Ellison",
        series: Some(("Ender Saga", "1")),
        minutes: 717,
    },
    SampleTitle {
        store: AUDIBLE,
        product_id: "demo-all-the-light-we-cannot-see",
        title: "All the Light We Cannot See",
        author: "Anthony Doerr",
        narrators: "Zach Appelman",
        series: None,
        minutes: 962,
    },
    SampleTitle {
        store: LIBRO,
        product_id: "demo-the-book-thief",
        title: "The Book Thief",
        author: "Markus Zusak",
        narrators: "Allan Corduner",
        series: None,
        minutes: 836,
    },
    SampleTitle {
        store: LIBRO,
        product_id: "demo-pachinko",
        title: "Pachinko",
        author: "Min Jin Lee",
        narrators: "Allison Hiroto",
        series: None,
        minutes: 1096,
    },
    SampleTitle {
        store: AUDIBLE,
        product_id: "demo-gone-girl",
        title: "Gone Girl",
        author: "Gillian Flynn",
        narrators: "Julia Whelan, Kirby Heyborne",
        series: None,
        minutes: 1151,
    },
    SampleTitle {
        store: CHIRP,
        product_id: "demo-the-girl-with-the-dragon-tattoo",
        title: "The Girl with the Dragon Tattoo",
        author: "Stieg Larsson",
        narrators: "Simon Vance",
        series: Some(("Millennium", "1")),
        minutes: 979,
    },
    SampleTitle {
        store: AUDIBLE,
        product_id: "demo-and-then-there-were-none",
        title: "And Then There Were None",
        author: "Agatha Christie",
        narrators: "Dan Stevens",
        series: None,
        minutes: 361,
    },
    SampleTitle {
        store: AUDIBLE,
        product_id: "demo-sapiens",
        title: "Sapiens",
        author: "Yuval Noah Harari",
        narrators: "Derek Perkins",
        series: None,
        minutes: 917,
    },
    SampleTitle {
        store: AUDIBLE,
        product_id: "demo-born-a-crime",
        title: "Born a Crime",
        author: "Trevor Noah",
        narrators: "Trevor Noah",
        series: None,
        minutes: 524,
    },
    SampleTitle {
        store: LIBRO,
        product_id: "demo-atomic-habits",
        title: "Atomic Habits",
        author: "James Clear",
        narrators: "James Clear",
        series: None,
        minutes: 335,
    },
];

/// Titles Sam's branch shared before it went offline. Their files never
/// arrived, so they wait on the branch.
const BRANCH: &[SampleTitle] = &[
    SampleTitle {
        store: AUDIBLE,
        product_id: "demo-fourth-wing",
        title: "Fourth Wing",
        author: "Rebecca Yarros",
        narrators: "Rebecca Soler, Teddy Hamilton",
        series: Some(("The Empyrean", "1")),
        minutes: 1229,
    },
    SampleTitle {
        store: AUDIBLE,
        product_id: "demo-the-hobbit",
        title: "The Hobbit",
        author: "J. R. R. Tolkien",
        narrators: "Andy Serkis",
        series: None,
        minutes: 625,
    },
    SampleTitle {
        store: LIBRO,
        product_id: "demo-circe",
        title: "Circe",
        author: "Madeline Miller",
        narrators: "Perdita Weeks",
        series: None,
        minutes: 728,
    },
    SampleTitle {
        store: CHIRP,
        product_id: "demo-educated",
        title: "Educated",
        author: "Tara Westover",
        narrators: "Julia Whelan",
        series: None,
        minutes: 730,
    },
];

/// A work on Sam's wishlist.
struct WishTitle {
    /// Key of the work's [`StoreRecords`] entry.
    key: &'static str,
    /// Title of the work.
    title: &'static str,
    /// Author, as a storefront would list it.
    author: &'static str,
}

/// Works on Sam's wishlist. Their records come from Audible's catalog,
/// which every wishlist title is sold in.
const WISHLIST: &[WishTitle] = &[
    WishTitle {
        key: "demo-wish-wind-and-truth",
        title: "Wind and Truth",
        author: "Brandon Sanderson",
    },
    WishTitle {
        key: "demo-wish-iron-flame",
        title: "Iron Flame",
        author: "Rebecca Yarros",
    },
    WishTitle {
        key: "demo-wish-james",
        title: "James",
        author: "Percival Everett",
    },
    WishTitle {
        key: "demo-wish-the-women",
        title: "The Women",
        author: "Kristin Hannah",
    },
];

/// Storefront records found for the sample titles, by [`Lookup::key`].
pub type StoreRecords = BTreeMap<&'static str, CatalogHit>;

/// Storefront records for the sample titles as the storefront plugins
/// returned them, by [`Lookup::key`], committed in `records.json`.
///
/// The demo's own lookups run from a datacenter, where a storefront may
/// refuse or time out. These records stand in for a lookup that fails, so
/// every sample title is a real store record. Libro.fm's records come from
/// its app catalog's details, so they carry descriptions and prices. Refresh
/// them from a network the stores answer with `bookclerk-demo-seed
/// --write-records crates/bookclerk-demo-seed/records.json`.
const RECORDS_JSON: &str = include_str!("../records.json");

/// The committed storefront records (`records.json`) for the current
/// sample titles; entries for titles no longer sampled are dropped.
///
/// # Errors
///
/// Returns an error when `records.json` is not a JSON object of catalog
/// records.
pub fn committed_records() -> anyhow::Result<StoreRecords> {
    parse_records(RECORDS_JSON)
}

/// Parses a records file: a JSON object from [`Lookup::key`] to a catalog
/// record, keeping only keys of current sample titles.
///
/// # Errors
///
/// Returns an error when `json` is not such an object.
pub fn parse_records(json: &str) -> anyhow::Result<StoreRecords> {
    let parsed: BTreeMap<String, CatalogHit> =
        serde_json::from_str(json).context("parse the storefront records")?;
    Ok(lookups()
        .into_iter()
        .filter_map(|lookup| parsed.get(lookup.key).map(|hit| (lookup.key, hit.clone())))
        .collect())
}

/// Live lookups over the committed records: a title the live lookup found
/// keeps that record, and one it missed falls back to `committed` unless a
/// live record already holds that product id, so a stale committed record
/// never pushes out a fresh one. No two titles share a product id.
#[must_use]
pub fn merge_records(live: StoreRecords, committed: StoreRecords) -> StoreRecords {
    let mut records = distinct_records(live);
    let mut taken: BTreeSet<(&str, String)> = lookups()
        .into_iter()
        .filter_map(|lookup| {
            records
                .get(lookup.key)
                .map(|hit| (lookup.store, hit.product_id.clone()))
        })
        .collect();
    for lookup in lookups() {
        if records.contains_key(lookup.key) {
            continue;
        }
        if let Some(hit) = committed.get(lookup.key) {
            if taken.insert((lookup.store, hit.product_id.clone())) {
                records.insert(lookup.key, hit.clone());
            }
        }
    }
    records
}

/// `records` as the pretty-printed JSON `records.json` holds, one key per
/// title in sorted order, so a refresh diffs cleanly.
///
/// # Errors
///
/// Returns an error when a record cannot be serialized.
pub fn records_json(records: &StoreRecords) -> anyhow::Result<String> {
    let mut json = serde_json::to_string_pretty(records).context("write the records")?;
    json.push('\n');
    Ok(json)
}

/// Name of the file, beside the library, that holds the storefront records
/// of a seed that has not finished. It is written before the first sample
/// row and removed after the last, so a seed that finds one was interrupted.
pub const PENDING_RECORDS: &str = ".demo-seed-records.json";

/// The records an interrupted seed was writing, or `None` when no seed was
/// interrupted.
///
/// The next run must use these rather than look the titles up again: the
/// storefronts may answer differently, and a title seeded under one product
/// id would be added a second time under another.
///
/// # Errors
///
/// Returns an error when the file exists but cannot be read or parsed.
pub fn pending_records(files_dir: &Path) -> anyhow::Result<Option<StoreRecords>> {
    let path = files_dir.join(PENDING_RECORDS);
    match std::fs::read_to_string(&path) {
        Ok(json) => parse_records(&json)
            .with_context(|| format!("read {}", path.display()))
            .map(Some),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err).with_context(|| format!("read {}", path.display())),
    }
}

/// Records that a seed with `records` is starting ([`pending_records`]).
///
/// The file appears whole or not at all: it is written under another name
/// and renamed, so an interruption never leaves half of one.
///
/// # Errors
///
/// Returns an error when the file cannot be written.
pub fn begin_seed(files_dir: &Path, records: &StoreRecords) -> anyhow::Result<()> {
    let path = files_dir.join(PENDING_RECORDS);
    let partial = files_dir.join(format!("{PENDING_RECORDS}.partial"));
    std::fs::write(&partial, records_json(records)?)
        .with_context(|| format!("write {}", partial.display()))?;
    std::fs::rename(&partial, &path).with_context(|| format!("write {}", path.display()))
}

/// Records that the seed [`begin_seed`] started has written everything.
///
/// # Errors
///
/// Returns an error when the file cannot be removed.
pub fn finish_seed(files_dir: &Path) -> anyhow::Result<()> {
    remove_file_if_present(&files_dir.join(PENDING_RECORDS))
}

/// One title to look up in a storefront's public catalog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Lookup {
    /// Key the record is stored under in [`StoreRecords`].
    pub key: &'static str,
    /// Plugin id ([`Storefront::id`]) of the storefront to search.
    pub store: &'static str,
    /// Title to search for and match.
    pub title: &'static str,
    /// Author the matching record must list.
    pub author: &'static str,
}

/// Every title the seed writes, as catalog lookups: the library, the
/// branch and the wishlist.
#[must_use]
pub fn lookups() -> Vec<Lookup> {
    LIBRARY
        .iter()
        .chain(BRANCH)
        .map(|sample| Lookup {
            key: sample.product_id,
            store: sample.store.id,
            title: sample.title,
            author: sample.author,
        })
        .chain(WISHLIST.iter().map(|wish| Lookup {
            key: wish.key,
            store: AUDIBLE.id,
            title: wish.title,
            author: wish.author,
        }))
        .collect()
}

/// Lowercase words of `text`, letters and digits only, so punctuation and
/// spacing differences between storefronts do not matter.
fn words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// `text` without a trailing `: subtitle` or `(…)` part.
fn main_title(text: &str) -> &str {
    let end = text.find([':', '(']).unwrap_or(text.len());
    text[..end].trim()
}

/// How well a catalog title matches the wanted one; `None` when it does not.
///
/// 3 = same words; 2 = same words once the catalog's subtitle or
/// parenthetical is dropped (a store that folds "Book One" into the title);
/// 1 = every wanted word appears in order and the wanted title has at least
/// four words (a store that adds a series number, like
/// "Mistborn 1: The Final Empire (1 of 3)"). Short titles must match more
/// closely so "Dune" never matches "Dune Messiah".
fn title_score(wanted: &str, found: &str) -> Option<u8> {
    let want = words(wanted);
    let got = words(found);
    if want == got {
        return Some(3);
    }
    if want == words(main_title(found)) {
        return Some(2);
    }
    let mut rest = got.iter();
    let in_order = want.iter().all(|w| rest.any(|g| g == w));
    (want.len() >= 4 && in_order && got.len() <= want.len() + 2).then_some(1)
}

/// Whether `authors` (a storefront's comma- or `&`-separated list) names
/// `wanted`: some entry has the same surname and a first name with the same
/// initial, so "J. R. R. Tolkien" matches "J.R.R. Tolkien" but "Brian
/// Herbert" does not match "Frank Herbert".
fn lists_author(authors: &str, wanted: &str) -> bool {
    let want = words(wanted);
    let (Some(first), Some(last)) = (want.first(), want.last()) else {
        return false;
    };
    authors
        .split([',', '&', ';'])
        .flat_map(|entry| entry.split(" and "))
        .map(words)
        .any(|name| {
            name.last() == Some(last)
                && name
                    .first()
                    .is_some_and(|f| f.chars().next() == first.chars().next())
        })
}

/// The catalog search text for `lookup`: the title up to any `(…)` part,
/// then the author's surname.
///
/// GraphicAudio's catalog search finds a title only from its plain words:
/// punctuation or an author name makes it fall back to an alphabetical
/// listing of the whole catalog. Its query is the title's words alone.
#[must_use]
pub fn search_query(lookup: &Lookup) -> String {
    let title = lookup
        .title
        .split('(')
        .next()
        .unwrap_or(lookup.title)
        .trim();
    if lookup.store == GRAPHIC_AUDIO.id {
        return words(title).join(" ");
    }
    match words(lookup.author).pop() {
        Some(surname) => format!("{title} {surname}"),
        None => title.to_owned(),
    }
}

/// The search hit that is the wanted title by the wanted author, or `None`.
///
/// A hit that lists authors must list the wanted one (same surname and
/// first initial). A GraphicAudio hit without authors is judged on its
/// title alone, because that store never returns them; any other store's
/// authorless hit is refused. Among
/// matching hits the closest title wins, then one already released (a
/// pre-order of a new recording is not the edition a listener owns, by
/// `now`), then the store's own ranking.
#[must_use]
pub fn best_match<'a>(
    lookup: &Lookup,
    hits: &'a [CatalogHit],
    now: DateTime<Utc>,
) -> Option<&'a CatalogHit> {
    hits.iter()
        .filter(|hit| !hit.product_id.trim().is_empty())
        .filter(|hit| match present(hit.authors().as_ref()) {
            Some(authors) => lists_author(&authors, lookup.author),
            None => lookup.store == GRAPHIC_AUDIO.id,
        })
        .filter_map(|hit| {
            title_score(lookup.title, &hit.title).map(|score| (score, released(hit, now), hit))
        })
        // `max_by_key` keeps the last of equal keys; reverse so the store's
        // first-ranked hit wins a tie.
        .rev()
        .max_by_key(|(score, released, _)| (*score, *released))
        .map(|(_, _, hit)| hit)
}

/// Whether `hit` is out by `now`; a hit without a readable release date
/// counts as released.
fn released(hit: &CatalogHit, now: DateTime<Utc>) -> bool {
    hit.published_at
        .as_deref()
        .and_then(release_date)
        .is_none_or(|at| at <= now)
}

/// `records` without entries whose product id another title already took,
/// so two sample titles never become one book (the first, in
/// [`lookups`] order, keeps it).
#[must_use]
pub fn distinct_records(mut records: StoreRecords) -> StoreRecords {
    let mut taken = BTreeSet::new();
    for lookup in lookups() {
        let duplicate = records
            .get(lookup.key)
            .is_some_and(|hit| !taken.insert((lookup.store, hit.product_id.clone())));
        if duplicate {
            records.remove(lookup.key);
        }
    }
    records
}

/// Parses a storefront release date (RFC 3339 or `YYYY-MM-DD`).
fn release_date(raw: &str) -> Option<DateTime<Utc>> {
    let raw = raw.trim();
    DateTime::parse_from_rfc3339(raw)
        .map(|at| at.to_utc())
        .ok()
        .or_else(|| {
            chrono::NaiveDate::parse_from_str(raw.get(..10)?, "%Y-%m-%d")
                .ok()?
                .and_hms_opt(0, 0, 0)
                .map(|at| at.and_utc())
        })
}

/// `value` when it holds more than whitespace.
fn present(value: Option<&String>) -> Option<String> {
    value.filter(|v| !v.trim().is_empty()).cloned()
}

/// What [`seed`] wrote, for the log and for tests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SeedReport {
    /// Library user id of Sam.
    pub user_id: i64,
    /// Books added from Sam's store accounts.
    pub books: usize,
    /// Titles Sam's branch shared.
    pub branch_titles: u64,
    /// Wishlist items added for Sam.
    pub wishlist: usize,
}

/// Whether [`seed`] starts from nothing or finishes an interrupted run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SeedStart {
    /// No run was interrupted: a library that has Sam is complete, and is
    /// left alone.
    Fresh,
    /// An earlier run stopped part way ([`pending_records`] found its
    /// records): whatever it did not write is added, and what it did write
    /// is kept.
    Resume,
}

/// Outcome of [`seed`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Seeded {
    /// The sample data was written.
    Wrote(SeedReport),
    /// The library already has the sample user; nothing was written.
    AlreadySeeded,
}

/// Adds the sample library user, their books, wishlist and offline branch.
///
/// Runs once on a fresh demo library, before bookclerkd starts. A library
/// that already has [`SAMPLE_LOGIN`] is left alone, so running it twice
/// changes nothing, unless `start` says the earlier run was interrupted.
/// Every step then finds what that run wrote and adds only what is missing,
/// as long as `records` are the ones it used: a title given another record
/// would be another listing, so another book.
///
/// # Arguments
///
/// * `store` - The open library.
/// * `start` - Whether an earlier run was interrupted.
/// * `library_id` - The library id, recorded on the branch's node row.
/// * `plugin_keys` - PluginKey of each enrolled storefront, by plugin id
///   ([`Storefront::id`]). A storefront missing from it gets no account and
///   its titles are left out, so an image without one still gets the rest.
/// * `records` - Storefront records for the titles, by [`Lookup::key`]
///   (pass them through [`distinct_records`]). A title without one keeps
///   the fields listed in this crate.
/// * `when` - The time the library was seeded; purchase dates and the
///   branch's last heartbeat count back from it.
///
/// # Returns
///
/// What was written, or [`Seeded::AlreadySeeded`].
///
/// # Errors
///
/// Returns an error when a write fails or the branch catalog refuses the
/// branch, which means the library code changed what makes a branch trusted.
pub async fn seed(
    store: &LibraryStore,
    start: SeedStart,
    library_id: &str,
    plugin_keys: &BTreeMap<&str, String>,
    records: &StoreRecords,
    when: DateTime<Utc>,
) -> anyhow::Result<Seeded> {
    let user = match (store.get_user_by_login_name(SAMPLE_LOGIN).await?, start) {
        (Some(_), SeedStart::Fresh) => return Ok(Seeded::AlreadySeeded),
        (Some(user), SeedStart::Resume) => user,
        (None, SeedStart::Fresh | SeedStart::Resume) => store
            .create_user_with_profile(
                UserRole::Member,
                Some(SAMPLE_NAME),
                Some(SAMPLE_LOGIN),
                None,
                None,
            )
            .await
            .context("create the sample user")?,
    };
    let identity = store
        .ensure_local_portal_identity(user.id, Some(SAMPLE_NAME))
        .await
        .context("create the sample user's identity")?;

    for front in STOREFRONTS {
        let Some(key) = plugin_keys.get(front.id) else {
            continue;
        };
        store
            .upsert_account(
                key,
                SAMPLE_ACCOUNT,
                "us",
                Some(front.label),
                false,
                front.id,
            )
            .await
            .with_context(|| format!("add the sample {} account", front.id))?;
        store
            .link_account(identity.id, key, SAMPLE_ACCOUNT, front.id)
            .await
            .with_context(|| format!("link the sample {} account", front.id))?;
    }
    pool_records(store, plugin_keys, records, when).await?;
    let mut books = 0;
    for (i, sample) in LIBRARY.iter().enumerate() {
        let Some(key) = plugin_keys.get(sample.store.id) else {
            continue;
        };
        let hit = records.get(sample.product_id);
        let mut book = new_book(sample, hit);
        book.plugin_key = key.clone();
        book.purchased_at = Some(bought_at(i, when));
        let record = store
            .upsert_book(&book)
            .await
            .with_context(|| format!("add {}", sample.title))?;
        store
            .set_holding_acquire_status(
                &record.holding_id,
                AcquireStatus::Acquired,
                Some(&storage_key(sample)),
                None,
            )
            .await
            .with_context(|| format!("mark {} acquired", sample.title))?;
        // Seen by the library itself, so it stays the sample patron's own
        // book when a visitor gives them a reading limit.
        store
            .mark_holdings_seen(
                key,
                SAMPLE_ACCOUNT,
                "seed",
                &[sample.product_id.to_owned()],
                Reporter::Library,
            )
            .await
            .with_context(|| format!("vouch for {}", sample.title))?;
        if let Some(hit) = hit {
            store
                .enrich_edition(&record.edition_id, &enrichment(sample.store.id, hit))
                .await
                .with_context(|| format!("add the store record of {}", sample.title))?;
        }
        books += 1;
    }

    for wish in WISHLIST {
        let hit = records.get(wish.key);
        let request = store
            .create_title_request(&NewTitleRequest {
                uuid: None,
                identity_id: Some(identity.id),
                title: hit.map_or(wish.title, |h| h.title.as_str()).to_owned(),
                authors: Some(
                    hit.and_then(|h| present(h.authors().as_ref()))
                        .unwrap_or_else(|| wish.author.to_owned()),
                ),
                asin: hit.and_then(|h| present(h.asin().as_ref())),
                isbn: hit.and_then(|h| present(h.isbn().as_ref())),
                notes: None,
                status: RequestStatus::Open,
                resolved_edition_id: None,
                cover_url: hit.and_then(|h| present(h.cover_url.as_ref())),
            })
            .await
            .with_context(|| format!("wish for {}", wish.title))?;
        if let Some(hit) = hit {
            store
                .upsert_title_request_sources(request.id, &[wish_source(hit)])
                .await
                .with_context(|| format!("store record of the wish for {}", wish.title))?;
        }
    }

    let branch_titles = add_branch(store, library_id, user.id, plugin_keys, records, when).await?;
    add_store_text(store, plugin_keys, records).await?;
    Ok(Seeded::Wrote(SeedReport {
        user_id: user.id,
        books,
        branch_titles,
        wishlist: WISHLIST.len(),
    }))
}

/// When Sam bought a title: one every six days, the last two weeks ago.
///
/// # Arguments
///
/// * `place` - Its place in [`LIBRARY`].
/// * `when` - The time the library was seeded.
fn bought_at(place: usize, when: DateTime<Utc>) -> DateTime<Utc> {
    let later = LIBRARY.len().saturating_sub(place.saturating_add(1));
    when - Duration::days(14 + i64::try_from(later).unwrap_or(0) * 6)
}

/// Marketplace the sample accounts shop in and their records were read from.
const SAMPLE_MARKETPLACE: &str = "us";

/// Pools the storefront record of every sample title, before any of them is
/// held, shared or wished for.
///
/// The rows the seed writes afterwards name people and series by name only.
/// A record also carries the store's own ids for them, which is what lets
/// bookclerkd ask the store for an author's biography and picture, and what
/// tells the library that two stores' "Andy Weir" is one person. A title
/// without a record has no such ids and is left out.
///
/// # Errors
///
/// Returns an error when a write fails.
async fn pool_records(
    store: &LibraryStore,
    plugin_keys: &BTreeMap<&str, String>,
    records: &StoreRecords,
    when: DateTime<Utc>,
) -> anyhow::Result<()> {
    let listings: Vec<_> = lookups()
        .iter()
        .filter_map(|lookup| {
            let plugin_key = plugin_keys.get(lookup.store)?;
            let hit = records.get(lookup.key)?;
            Some(bookclerk_discover::catalog_listing(
                plugin_key,
                SAMPLE_MARKETPLACE,
                hit,
                when,
            ))
        })
        .collect();
    store
        .record_catalog_listings(&listings)
        .await
        .context("pool the sample titles' store records")?;
    Ok(())
}

/// Writes each seeded title's storefront record onto its store listing, as
/// the store's own answer for a title the library already lists would.
///
/// A scan reports no cover, synopsis or rating, so without this the seeded
/// listings carry only scan text. The record's cover also becomes the cover
/// of the edition the listing sells, so Sam's books and the branch's titles
/// show their covers as editions of the library, not only through their work.
async fn add_store_text(
    store: &LibraryStore,
    plugin_keys: &BTreeMap<&str, String>,
    records: &StoreRecords,
) -> anyhow::Result<()> {
    let texts: Vec<(ListingKey, ListingDetail)> = LIBRARY
        .iter()
        .chain(BRANCH)
        .filter_map(|sample| {
            let plugin_key = plugin_keys.get(sample.store.id)?;
            let hit = records.get(sample.product_id)?;
            let book = new_book(sample, Some(hit));
            let key = ListingKey {
                plugin_key: plugin_key.clone(),
                marketplace: listing_marketplace(&book.marketplace),
                product_id: bookclerk_resolve::stored_product_id(&book.product_id),
            };
            Some((key, ListingDetail::of_catalog_hit(hit)))
        })
        .collect();
    store
        .record_store_text(&texts)
        .await
        .context("add the store text of the sample titles")?;
    // A branch's catalog names a title and its people and nothing more.
    // The library's own lookup of a title it newly lists adds the rest;
    // the seed stands in for it, as it does for Sam's own books, so a
    // branch title is known by more than its name.
    for sample in BRANCH {
        let (Some(plugin_key), Some(hit)) = (
            plugin_keys.get(sample.store.id),
            records.get(sample.product_id),
        ) else {
            continue;
        };
        let book = new_book(sample, Some(hit));
        let Some(edition) = store
            .edition_of_listing(
                plugin_key,
                &listing_marketplace(&book.marketplace),
                &book.product_id,
            )
            .await
            .with_context(|| format!("find the edition of {}", sample.title))?
        else {
            continue;
        };
        store
            .enrich_edition(&edition, &enrichment(sample.store.id, hit))
            .await
            .with_context(|| format!("add the store record of {}", sample.title))?;
    }
    Ok(())
}

/// The marketplace a listing of `market` is stored under: lower-cased, and
/// a storefront's own spelling (`en-US`, padded) as no marketplace.
fn listing_marketplace(market: &str) -> String {
    let market = market.trim().to_ascii_lowercase();
    if bookclerk_node_proto::is_marketplace(&market) {
        market
    } else {
        String::new()
    }
}

/// Where the library keeps a sample title's audio, as an acquire would name it.
fn storage_key(sample: &SampleTitle) -> String {
    format!("{}/{}/{}.m4b", sample.author, sample.title, sample.title)
}

/// The library row a scan of Sam's account would write for `sample`: from
/// the storefront record `hit` when there is one, else from the sample.
fn new_book(sample: &SampleTitle, hit: Option<&CatalogHit>) -> NewBook {
    let Some(hit) = hit else {
        let mut book = NewBook::minimal(sample.product_id, SAMPLE_ACCOUNT, "us", sample.title);
        book.asin = None;
        book.source = sample.store.id.to_owned();
        book.authors = Some(sample.author.to_owned());
        book.narrators = Some(sample.narrators.to_owned());
        book.series = sample.series.map(|(name, _)| name.to_owned());
        book.series_index = sample.series.map(|(_, index)| index.to_owned());
        book.length_minutes = Some(sample.minutes);
        return book;
    };
    let mut book = NewBook::minimal(&hit.product_id, SAMPLE_ACCOUNT, "us", &hit.title);
    book.source = sample.store.id.to_owned();
    book.asin = present(hit.asin().as_ref());
    book.isbn = present(hit.isbn().as_ref());
    book.authors = present(hit.authors().as_ref()).or_else(|| Some(sample.author.to_owned()));
    book.narrators =
        present(hit.narrators().as_ref()).or_else(|| Some(sample.narrators.to_owned()));
    // A store that leaves the series out keeps the sample's.
    let (series, series_index) = match present(hit.series().as_ref()) {
        Some(series) => (Some(series), present(hit.series_index().as_ref())),
        None => (
            sample.series.map(|(name, _)| name.to_owned()),
            sample.series.map(|(_, index)| index.to_owned()),
        ),
    };
    book.series = series;
    book.series_index = series_index;
    book.subtitle = present(hit.subtitle.as_ref());
    book.publisher = present(hit.publisher.as_ref());
    book.categories = present(hit.categories.as_ref());
    book.length_minutes = hit.length_minutes.or(Some(sample.minutes));
    book.published_at = hit.published_at.as_deref().and_then(release_date);
    book
}

/// The enrichment fields of a storefront record: what a scan does not
/// carry but the record has (cover art, description, language).
fn enrichment(store: &str, hit: &CatalogHit) -> EditionEnrichment {
    EditionEnrichment {
        asin: None,
        description: present(hit.description.as_ref()),
        language: present(hit.language.as_ref()),
        cover_url: present(hit.cover_url.as_ref()),
        subjects: None,
        categories: present(hit.categories.as_ref()),
        source: store.to_owned(),
        confidence: 1.0,
        work_vouched: None,
    }
}

/// What a wish made from a storefront's search result keeps of that
/// result: the book's series, categories and synopsis, as the web app sends
/// them when a person wishes for a title they found.
///
/// Without it a wished work is known by its title and author alone, which
/// is too little for its place in Sam's taste. It carries no price: the
/// storefront is asked for today's when the wishlist is shown.
fn wish_source(hit: &CatalogHit) -> NewTitleRequestSource {
    NewTitleRequestSource {
        source: AUDIBLE.id.to_owned(),
        product_id: hit.product_id.clone(),
        title: Some(hit.title.clone()),
        subtitle: present(hit.subtitle.as_ref()),
        authors: present(hit.authors().as_ref()),
        narrators: present(hit.narrators().as_ref()),
        series: present(hit.series().as_ref()),
        series_index: present(hit.series_index().as_ref()),
        asin: present(hit.asin().as_ref()),
        isbn: present(hit.isbn().as_ref()),
        description: present(hit.description.as_ref()),
        publisher: present(hit.publisher.as_ref()),
        length_minutes: hit.length_minutes,
        published_at: present(hit.published_at.as_ref()),
        categories: present(hit.categories.as_ref()),
        language: present(hit.language.as_ref()),
        cover_url: present(hit.cover_url.as_ref()),
        ..NewTitleRequestSource::default()
    }
}

/// Enrolls Sam's branch, lets it share the [`BRANCH`] titles of the enrolled
/// storefronts (`plugin_keys`) through the same catalog code a live branch's
/// sync uses, and leaves it silent for [`BRANCH_SILENT_FOR`]. Rows an
/// interrupted run already added are kept, and its titles are sent again,
/// which records each one once.
///
/// # Returns
///
/// The number of titles the catalog recorded.
async fn add_branch(
    store: &LibraryStore,
    library_id: &str,
    owner: i64,
    plugin_keys: &BTreeMap<&str, String>,
    records: &StoreRecords,
    when: DateTime<Utc>,
) -> anyhow::Result<u64> {
    let last_seen = (when - BRANCH_SILENT_FOR).to_rfc3339();
    let enrolled = (when - Duration::days(30)).to_rfc3339();
    if nodes::Entity::find_by_id(SAMPLE_BRANCH)
        .one(store.db())
        .await
        .context("look for the sample branch")?
        .is_none()
    {
        nodes::ActiveModel {
            node_id: Set(SAMPLE_BRANCH.into()),
            library_id: Set(library_id.into()),
            created_at: Set(enrolled.clone()),
            incarnation: Set("demo".into()),
            heartbeat_at: Set(last_seen.clone()),
            software_version: Set(env!("CARGO_PKG_VERSION").into()),
            schema_state: Set("current".into()),
            compatible: Set(1),
            target: Set(String::new()),
            labels_json: Set("[]".into()),
            kind: Set("branch".into()),
            owner_user_id: Set(Some(owner)),
            owner_confirmed: Set(1),
            ..Default::default()
        }
        .insert(store.db())
        .await
        .context("add the sample branch")?;
    }
    if node_credentials::Entity::find_by_id(SAMPLE_BRANCH)
        .one(store.db())
        .await
        .context("look for the sample branch's keys")?
        .is_none()
    {
        // Placeholder keys: the branch never connects, so they never verify
        // anything; the row is what makes the library treat it as a branch.
        node_credentials::ActiveModel {
            node_id: Set(SAMPLE_BRANCH.into()),
            sign_public_key: Set(vec![0; 32]),
            box_public_key: Set(vec![0; 32]),
            link_id: Set(format!("demo-{SAMPLE_BRANCH}")),
            enrolled_at: Set(enrolled),
            revoked_at: Set(None),
            last_connected_at: Set(Some(last_seen.clone())),
        }
        .insert(store.db())
        .await
        .context("trust the sample branch")?;
    }

    let opened = match begin_catalog(store, SAMPLE_BRANCH, true, false).await? {
        CatalogBegin::Opened(opened) => opened,
        CatalogBegin::Refused(reason) => bail!("the library refused the sample branch: {reason}"),
    };
    // Like the library, only titles of storefronts the image enrolled.
    let titles: Vec<CatalogTitle> = BRANCH
        .iter()
        .filter(|sample| plugin_keys.contains_key(sample.store.id))
        .map(|sample| catalog_title(sample, records.get(sample.product_id)))
        .collect();
    let upserted = match accept_catalog_batch(
        store,
        SAMPLE_BRANCH,
        opened.fence,
        &opened.cursor,
        true,
        &titles,
    )
    .await?
    {
        CatalogAccept::Accepted { upserted, .. } => upserted,
        other => bail!("the library did not accept the sample branch's titles: {other:?}"),
    };
    // Catalog sync does not touch the heartbeat; set it last so nothing
    // above refreshes it.
    nodes::Entity::update_many()
        .col_expr(
            nodes::Column::HeartbeatAt,
            sea_orm::sea_query::Expr::value(last_seen.clone()),
        )
        .col_expr(
            nodes::Column::CatalogSyncedAt,
            sea_orm::sea_query::Expr::value(Some(last_seen)),
        )
        .filter(nodes::Column::NodeId.eq(SAMPLE_BRANCH))
        .exec(store.db())
        .await
        .context("age the sample branch")?;
    Ok(upserted)
}

/// The catalog entry a branch would send for `sample`, from the storefront
/// record `hit` when there is one.
fn catalog_title(sample: &SampleTitle, hit: Option<&CatalogHit>) -> CatalogTitle {
    let key = storage_key(sample);
    let book = new_book(sample, hit);
    CatalogTitle {
        store: sample.store.id.into(),
        product_id: book.product_id,
        // A storefront's own spelling is sent as no marketplace rather than
        // refusing the whole sample batch.
        marketplace: listing_marketplace(&book.marketplace),
        metadata: CatalogMetadata {
            title: book.title,
            subtitle: book.subtitle,
            authors: book.authors,
            narrators: book.narrators,
            series: book.series,
            series_index: book.series_index,
            asin: book.asin,
            isbn: book.isbn,
            publisher: book.publisher,
            length_minutes: book.length_minutes,
            language: hit.and_then(|h| present(h.language.as_ref())),
            published_at: book.published_at.map(|at| at.to_rfc3339()),
            ..CatalogMetadata::default()
        },
        primary_key: key.clone(),
        pdf_key: None,
        files: vec![CatalogFile {
            key,
            size: u64::try_from(sample.minutes)
                .unwrap_or(0)
                .saturating_mul(480_000),
            content_type: Some("audio/mp4".into()),
            version: None,
        }],
    }
}

/// Replaces a search hit with its storefront's full catalog record (the
/// details call Discover makes for title dialogs), so a store whose search
/// rows are lean, such as Libro.fm, still seeds a description, publisher,
/// genres and price.
///
/// # Arguments
///
/// * `details` - The storefront's catalog-detail lookup for a product id
///   (the source's `catalog_detail`); only this call is made.
/// * `hit` - The search row [`best_match`] chose.
/// * `deadline` - When the lookup budget runs out.
///
/// # Returns
///
/// The full record under `hit`'s product id, or `hit` unchanged when the
/// details call fails, times out, finds nothing, or returns a different
/// product than the search matched (neither the same product id nor the
/// same ISBN).
pub async fn with_details<F, Fut>(
    details: F,
    hit: CatalogHit,
    deadline: tokio::time::Instant,
) -> CatalogHit
where
    F: FnOnce(String) -> Fut,
    Fut: std::future::Future<Output = bookclerk_source::Result<Option<CatalogHit>>>,
{
    let lookup = tokio::time::timeout_at(deadline, details(hit.product_id.clone()));
    match lookup.await {
        Ok(Ok(Some(mut full))) if same_product(&full, &hit) => {
            // Keep the id the search matched, so records stay keyed alike.
            full.product_id = hit.product_id;
            full
        }
        Ok(Ok(_)) => hit,
        Ok(Err(err)) => {
            tracing::warn!(product = %hit.product_id, %err, "catalog details failed");
            hit
        }
        Err(_) => {
            tracing::warn!(product = %hit.product_id, "catalog details timed out");
            hit
        }
    }
}

/// Whether a details record describes the same product as a search row: the
/// same product id, or the same ISBN when a store keys its search rows and
/// details differently (an ISBN on one, a slug on the other).
fn same_product(full: &CatalogHit, hit: &CatalogHit) -> bool {
    full.product_id == hit.product_id || hit.isbn().is_some_and(|isbn| full.isbn() == Some(isbn))
}

/// What one run of the seed binary does, from its command line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mode {
    /// No arguments: seed the library.
    Seed,
    /// `--write-records <path>`: look the sample titles up and write the
    /// records found to the path, seeding nothing.
    WriteRecords(std::path::PathBuf),
    /// `--bake-finish`: turn the seeded files dir into the template a demo
    /// image ships (`packaging/demo/bake-seed.sh`), removing every secret
    /// and runtime file a container must make for itself.
    BakeFinish,
    /// `--list-covers <path>`: write the cover URLs a new session's first
    /// pages can show to the path, one per line ([`covers::cover_urls`]).
    /// Run with bookclerkd stopped.
    ListCovers(std::path::PathBuf),
    /// `--queue-visitor-fetch`: queue the visitor's Discover candidate fetch
    /// ([`queue_visitor_fetch`]) and print its subject key. Run with
    /// bookclerkd stopped, after Sam's fetch has finished.
    QueueVisitorFetch,
    /// `--fill-pages`: read the store text and pictures of the seeded
    /// books' authors and series ([`pages::fill_pages`]). Run with
    /// bookclerkd stopped, after the seed.
    FillPages,
    /// `--bake-covers <path> <base-url>`: request each cover listed in the
    /// path from the bookclerkd at the base URL, so the bake's cover cache
    /// holds them ([`covers::warm`]).
    BakeCovers {
        /// The list `--list-covers` wrote.
        list: std::path::PathBuf,
        /// bookclerkd's address, such as `http://127.0.0.1:8787`.
        base: String,
    },
}

/// How many jobs the library's queue admits, from the `[jobs]` settings
/// bookclerkd will run with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JobLimits {
    /// Cap on pending plus running jobs.
    pub max_pending: i64,
    /// Claims a job gets before a failure is final.
    pub max_attempts: i64,
}

/// What [`seed_visitor`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VisitorSeeded {
    /// The visitor's Owner account was added.
    Wrote {
        /// Library user id of the visitor.
        user_id: i64,
    },
    /// The library already has an Owner; nothing was written.
    HasOwner,
}

/// Adds the demo visitor's Owner account, so a bake can prepare the
/// visitor's shelves before the image ships ([`queue_visitor_fetch`]).
///
/// Every demo session signs its visitor in as this Owner. Without it in
/// the template, each container made the account at boot, which changed
/// the library's membership (so Sam's baked feed was ranked again), and
/// then fetched, embedded and ranked the visitor's whole Discover pool
/// while the visitor waited. The account carries no secret: its password
/// is the public one the banner shows ([`VISITOR_PASSWORD_ENV`]), and no
/// ticket or session is minted here (a template must hold none).
///
/// # Arguments
///
/// * `store` - The open library.
/// * `password` - The visitor's public password.
///
/// # Returns
///
/// [`VisitorSeeded::Wrote`], or [`VisitorSeeded::HasOwner`] when an Owner
/// already exists.
///
/// # Errors
///
/// Returns an error when a write fails.
pub async fn seed_visitor(store: &LibraryStore, password: &str) -> anyhow::Result<VisitorSeeded> {
    if store.count_owners().await? > 0 {
        return Ok(VisitorSeeded::HasOwner);
    }
    let hash = bookclerk_library::hash_password(password).context("hash the visitor's password")?;
    let user = store
        .create_user_with_profile(
            UserRole::Owner,
            Some(VISITOR_NAME),
            Some(VISITOR_LOGIN),
            None,
            Some(&hash),
        )
        .await
        .context("create the visitor")?;
    store
        .ensure_local_portal_identity(user.id, Some(VISITOR_NAME))
        .await
        .context("create the visitor's identity")?;
    Ok(VisitorSeeded::Wrote { user_id: user.id })
}

/// Queues the visitor's Discover candidate fetch (`--queue-visitor-fetch`).
///
/// The bake runs it after Sam's fetch has finished, so the visitor's fetch
/// reads Sam's store answers from the day's call cache, where a cached
/// answer costs none of the fetch's call budget, and spends its budget on
/// calls Sam did not make. That is the pool a container used to fetch at
/// boot; fetched together with Sam's, both share one cold cache and the
/// visitor's pool came out about half the size.
///
/// # Arguments
///
/// * `store` - The open library.
/// * `limits` - The job queue's limits.
///
/// # Returns
///
/// The visitor's Discover subject key (`user:<id>`), which the bake looks
/// for in the job list.
///
/// # Errors
///
/// Returns an error when the library has no visitor, a read or write
/// fails, or the queue refuses the fetch.
pub async fn queue_visitor_fetch(
    store: &LibraryStore,
    limits: JobLimits,
) -> anyhow::Result<String> {
    let Some(visitor) = store.get_user_by_login_name(VISITOR_LOGIN).await? else {
        bail!("the library has no `{VISITOR_LOGIN}` user; seed it first");
    };
    let subject = DiscoverSubject::User(visitor.id).key();
    let outcome = store
        .enqueue_job(EnqueueJobSpec {
            kind: JobKind::DiscoverCandidates,
            payload: JobPayload {
                trigger: JobTrigger::Scheduler,
                subject: Some(subject.clone()),
                ..JobPayload::default()
            },
            priority: 0,
            max_attempts: limits.max_attempts,
            max_pending: limits.max_pending,
            run_after: None,
        })
        .await
        .context("queue the visitor's Discover fetch")?;
    match outcome {
        EnqueueOutcome::Created { .. } | EnqueueOutcome::Duplicate { .. } => Ok(subject),
        EnqueueOutcome::QueueFull => bail!("the job queue is full"),
    }
}

/// Parses the seed binary's arguments into a [`Mode`].
///
/// # Arguments
///
/// * `args` - The command-line arguments after the program name.
///
/// # Returns
///
/// The mode the arguments ask for.
///
/// # Errors
///
/// Returns an error for any other argument, a missing path, or an extra
/// argument.
pub fn parse_mode(mut args: impl Iterator<Item = String>) -> anyhow::Result<Mode> {
    let mode = match args.next() {
        None => return Ok(Mode::Seed),
        Some(flag) if flag == "--write-records" => match args.next() {
            Some(path) => Mode::WriteRecords(path.into()),
            None => bail!("--write-records needs a path"),
        },
        Some(flag) if flag == "--bake-finish" => Mode::BakeFinish,
        Some(flag) if flag == "--queue-visitor-fetch" => Mode::QueueVisitorFetch,
        Some(flag) if flag == "--fill-pages" => Mode::FillPages,
        Some(flag) if flag == "--list-covers" => match args.next() {
            Some(path) => Mode::ListCovers(path.into()),
            None => bail!("--list-covers needs a path"),
        },
        Some(flag) if flag == "--bake-covers" => match (args.next(), args.next()) {
            (Some(list), Some(base)) => Mode::BakeCovers {
                list: list.into(),
                base,
            },
            _ => bail!("--bake-covers needs a list path and bookclerkd's base URL"),
        },
        Some(other) => bail!("unexpected argument `{other}`"),
    };
    match args.next() {
        None => Ok(mode),
        Some(extra) => bail!("unexpected argument `{extra}`"),
    }
}

/// SQLite side files next to `library.db` that a finished bake must not
/// carry with data in them: each holds writes `library.db` may not have yet.
const SQLITE_SIDE_FILES: [&str; 2] = ["library.db-journal", "library.db-wal"];

/// SQLite's shared-memory index of the WAL next to `library.db`.
///
/// It only indexes `library.db-wal` and never holds a write of its own, so
/// it is removed whatever its size once the WAL is empty. The SQLite guest
/// keeps it, at its full size, when its last connection closes.
const SQLITE_WAL_INDEX: &str = "library.db-shm";

/// Deletes the files a seeded files dir holds that every demo container
/// must make for itself, so the dir can be baked into the image.
///
/// Removes `master.key` (the first daemon of each container mints and wraps
/// its own), the URL-signing keys of the covers and samples caches
/// (`covers/token.key` and `samples/token.key` under the cache dir), `logs/`, each plugin's `session-*` dirs under
/// `plugin-state/`, any joined library's plugin state
/// (`plugin-state/link-*`), empty SQLite side files, and the WAL index
/// (`library.db-shm`, which is meaningless without a WAL). Anything already absent
/// counts as removed.
///
/// # Arguments
///
/// * `files_dir` - The seeded `$BOOKCLERK_FILES_DIR`.
/// * `cache_dir` - Its cache dir (`paths.cache_dir`).
///
/// # Errors
///
/// Returns an error when a file cannot be removed, or when the rollback
/// journal or the WAL still holds data: it would carry writes the copied
/// `library.db` cannot see, so bookclerkd must stop first.
pub fn clear_install_files(files_dir: &Path, cache_dir: &Path) -> anyhow::Result<()> {
    remove_file_if_present(&bookclerk_library::master_key_path(files_dir))?;
    for cache in ["covers", "samples"] {
        remove_file_if_present(&cache_dir.join(cache).join("token.key"))?;
    }
    remove_dir_if_present(&files_dir.join("logs"))?;
    let state = files_dir.join("plugin-state");
    if state.is_dir() {
        for plugin in std::fs::read_dir(&state).context("list plugin-state")? {
            let plugin = plugin?;
            if plugin
                .file_name()
                .to_str()
                .is_some_and(bookclerk_plugin_host::LinkStateDir::is_leaf)
            {
                // A joined library's plugin state never belongs in a bake.
                remove_dir_if_present(&plugin.path())?;
                continue;
            }
            for entry in std::fs::read_dir(plugin.path()).context("list a plugin's state")? {
                let entry = entry?;
                if entry.file_name().to_string_lossy().starts_with("session-") {
                    remove_dir_if_present(&entry.path())?;
                }
            }
        }
    }
    for side in SQLITE_SIDE_FILES {
        let path = files_dir.join(side);
        let holds_data = std::fs::metadata(&path).is_ok_and(|meta| meta.len() > 0);
        if holds_data {
            bail!("{side} still holds data; stop bookclerkd before finishing the bake");
        }
        remove_file_if_present(&path)?;
    }
    remove_file_if_present(&files_dir.join(SQLITE_WAL_INDEX))?;
    Ok(())
}

/// Stops every plugin guest this process started, then clears the
/// per-install files ([`clear_install_files`]).
///
/// The database guest checkpoints its WAL and closes the library only when
/// it is stopped, so the SQLite side files are checked after that.
///
/// # Arguments
///
/// * `files_dir` - The seeded `$BOOKCLERK_FILES_DIR`.
/// * `cache_dir` - Its cache dir (`paths.cache_dir`).
/// * `grace` - Longest to wait for the guests to stop.
///
/// # Errors
///
/// Returns an error when a guest is still running once `grace` has passed,
/// or when [`clear_install_files`] fails.
pub async fn finish_install_files(
    files_dir: &Path,
    cache_dir: &Path,
    grace: std::time::Duration,
) -> anyhow::Result<()> {
    let left = bookclerk_plugin_host::stop_all_vats(grace).await;
    ensure_guests_stopped(left)?;
    clear_install_files(files_dir, cache_dir)
}

/// Fails when `left` guests were still running after the stop.
///
/// # Errors
///
/// Returns an error when `left` is not zero: the library may still have
/// writes in its WAL.
fn ensure_guests_stopped(left: usize) -> anyhow::Result<()> {
    if left > 0 {
        bail!("{left} plugin guest(s) did not stop; the library may still have writes in its WAL");
    }
    Ok(())
}

/// Removes a file, treating an absent one as removed.
///
/// # Errors
///
/// Returns any other I/O error.
fn remove_file_if_present(path: &Path) -> anyhow::Result<()> {
    match std::fs::remove_file(path) {
        Err(err) if err.kind() != std::io::ErrorKind::NotFound => {
            Err(err).with_context(|| format!("remove {}", path.display()))
        }
        _ => Ok(()),
    }
}

/// Removes a directory tree, treating an absent one as removed.
///
/// # Errors
///
/// Returns any other I/O error.
fn remove_dir_if_present(path: &Path) -> anyhow::Result<()> {
    match std::fs::remove_dir_all(path) {
        Err(err) if err.kind() != std::io::ErrorKind::NotFound => {
            Err(err).with_context(|| format!("remove {}", path.display()))
        }
        _ => Ok(()),
    }
}

/// Deploys a plugin's default instance on `node_id` as the operator, as
/// `plugins deploy` does; an instance already present is left alone.
///
/// See [`configure_store`] for the observability store's settings.
///
/// # Arguments
///
/// * `store` - The library.
/// * `node_id` - The node the instance should run on (this host's).
/// * `key` - The plugin's canonical key.
///
/// # Errors
///
/// Returns an error when the plugin has no default instance, the scheduler
/// manages it, or a deployment write fails or races another writer.
pub async fn deploy_on_node(store: &LibraryStore, node_id: &str, key: &str) -> anyhow::Result<()> {
    let actor = &ConfigActor::Operator {
        id: "demo-seed".into(),
    };
    let instance = default_instance_for_key(store, key)
        .await?
        .with_context(|| format!("no default instance for {key}"))?;
    // A scheduler-placed instance is not the seed's to deploy, as for
    // `plugins deploy`.
    ensure_hand_managed(store, &instance.id).await?;
    let present = DesiredState::operator(true);
    let current = match load_deployment_for_node(store, &instance.id, node_id).await? {
        Some(current) => current,
        None => ensure_plugin_deployment(store, actor, &instance.id, node_id, present).await?,
    };
    if current.desired == present {
        return Ok(());
    }
    let operation = format!(
        "demo-seed-deploy-{}-{}",
        instance.id,
        Utc::now().timestamp_micros()
    );
    match replace_plugin_deployment(
        store,
        actor,
        &current.deployment_id,
        current.revision,
        present,
        &operation,
    )
    .await?
    {
        DeploymentReplace::Applied(_) | DeploymentReplace::Replayed { .. } => Ok(()),
        DeploymentReplace::Conflict { current_revision } => {
            bail!("deployment of {key} changed concurrently (revision {current_revision})")
        }
    }
}

/// Gives the observability store's default instance [`STORE_SETTINGS`] and
/// turns observability on with traces, as `bookclerk plugins config set`
/// and `bookclerk observability set` would. Logs and metrics keep their
/// defaults (on), and every signal goes to the store.
///
/// # Arguments
///
/// * `store` - The library.
/// * `key` - The store plugin's canonical key.
///
/// # Errors
///
/// Returns an error when the plugin has no pinned schema or default
/// instance, a setting does not fit the schema, or a write fails or races
/// another writer.
pub async fn configure_store(store: &LibraryStore, key: &str) -> anyhow::Result<()> {
    let actor = ConfigActor::Operator {
        id: "demo-seed".into(),
    };
    let pinned = require_plugin_schema(store, key).await?;
    let instance = default_instance_for_key(store, key)
        .await?
        .with_context(|| format!("no default instance for {key}"))?;
    let document = load_instance_config(store, &instance.id).await?;
    let mut body = document.body.clone();
    for (setting, value) in STORE_SETTINGS {
        let parsed = parse_setting_text(&pinned.schema, setting, value)
            .with_context(|| format!("store setting {setting}"))?;
        set_setting(&mut body, setting, Some(parsed));
    }
    let operation = format!(
        "demo-seed-store-{}-{}",
        instance.id,
        Utc::now().timestamp_micros()
    );
    match replace_instance_config(
        store,
        &actor,
        &instance.id,
        &pinned.schema,
        document.revision,
        &body,
        &operation,
    )
    .await?
    {
        InstanceConfigReplace::Applied(_) | InstanceConfigReplace::Replayed { .. } => {}
        InstanceConfigReplace::Conflict { current_revision } => {
            bail!("the store's settings changed concurrently (revision {current_revision})")
        }
    }
    let current = load_observability_settings(store).await?;
    let revision = current.as_ref().map_or(0, |doc| doc.revision);
    let mut settings = current.map(|doc| doc.body).unwrap_or_default();
    settings.enabled = true;
    settings.traces.enabled = true;
    let operation = format!("demo-seed-observability-{}", Utc::now().timestamp_micros());
    match replace_observability_settings(store, &actor, revision, &settings, &operation).await? {
        ObservabilityReplace::Applied(_) | ObservabilityReplace::Replayed { .. } => Ok(()),
        ObservabilityReplace::Conflict { current_revision } => {
            bail!("observability settings changed concurrently (revision {current_revision})")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::ensure_guests_stopped;

    #[test]
    fn a_guest_left_running_fails_the_bake() {
        assert!(ensure_guests_stopped(0).is_ok());
        let err = ensure_guests_stopped(2).unwrap_err();
        assert!(err.to_string().contains("2 plugin guest(s)"), "{err}");
    }
}
