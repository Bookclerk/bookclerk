use std::sync::Mutex;

use async_trait::async_trait;
use bookclerk_enrich::{ChaptersAnswer, MetadataAnswer, ProvidedRecord, ProviderFailure};
use bookclerk_library::{NewBook, UserRole};
use bookclerk_plugin_sdk::{
    Credit, CreditRole, Identifier, IdentifierScheme, MediaKind, MetadataChaptersParams,
    MetadataLookupParams, MetadataRecord, MetadataSearchParams,
};
use bookclerk_resolve as resolve;

use super::*;

/// The ASIN the provider knows. A book titled with an ASIN is looked up as
/// it is, without a search.
const ASIN: &str = "B00TEST001";

/// Metadata providers that know [`ASIN`] and one title, and note each ask.
struct Known {
    /// The deployed providers.
    keys: Vec<String>,
    /// How many of them fail, from the last.
    down: usize,
    /// The pause those ask for.
    pause: Option<Duration>,
    /// What was asked, in order.
    asks: Mutex<Vec<String>>,
}

impl Known {
    fn new(keys: &[&str]) -> Self {
        Self {
            keys: keys.iter().map(ToString::to_string).collect(),
            down: 0,
            pause: None,
            asks: Mutex::default(),
        }
    }

    fn answer(&self, ask: String, record: Option<MetadataRecord>) -> MetadataAnswer {
        self.asks.lock().unwrap().push(ask);
        let failures: Vec<_> = self
            .keys
            .iter()
            .rev()
            .take(self.down)
            .map(|key| ProviderFailure {
                provider: key.clone(),
                message: "down".into(),
                retry_after: self.pause,
            })
            .collect();
        MetadataAnswer {
            records: record
                .filter(|_| failures.len() < self.keys.len())
                .into_iter()
                .map(|record| ProvidedRecord {
                    provider: self.keys[0].clone(),
                    record,
                })
                .collect(),
            failures,
        }
    }

    fn take_asks(&self) -> Vec<String> {
        std::mem::take(&mut self.asks.lock().unwrap())
    }
}

#[async_trait]
impl MetadataProviders for Known {
    fn provider_keys(&self) -> Vec<String> {
        self.keys.clone()
    }

    async fn lookup(&self, params: &MetadataLookupParams) -> MetadataAnswer {
        let value = params.identifiers[0].value.clone();
        let record = (value == ASIN).then(|| MetadataRecord {
            title: ASIN.into(),
            description: Some("A blurb".into()),
            length_minutes: Some(320),
            media_kind: MediaKind::Audio,
            identifiers: vec![Identifier {
                scheme: IdentifierScheme::Asin,
                value: ASIN.into(),
                marketplace: None,
            }],
            ..MetadataRecord::default()
        });
        self.answer(format!("lookup:{value}"), record)
    }

    async fn search(&self, params: &MetadataSearchParams) -> MetadataAnswer {
        let record = MetadataRecord {
            title: params.title.clone(),
            language: Some("eng".into()),
            credits: vec![Credit {
                name: "Ann Author".into(),
                role: CreditRole::Author,
                ..Credit::default()
            }],
            ..MetadataRecord::default()
        };
        let known = params.title == ASIN;
        self.answer(format!("search:{}", params.title), known.then_some(record))
    }

    async fn chapters(&self, _params: &MetadataChaptersParams) -> ChaptersAnswer {
        ChaptersAnswer::default()
    }
}

/// A library with no store account and one uploaded book per title.
async fn uploads(titles: &[&str]) -> (LibraryStore, Vec<String>) {
    let store = bookclerk_db_testkit_store::sqlite::open_store_memory()
        .await
        .unwrap();
    let owner = store
        .create_user(UserRole::Owner, Some("Olu"), None)
        .await
        .unwrap();
    let mut editions = Vec::new();
    for (n, title) in titles.iter().enumerate() {
        let draft = resolve::ListingDraft {
            reported_by: resolve::Reporter::Library,
            plugin_key: "core.import".into(),
            marketplace: None,
            product_id: format!("{n:032x}"),
            work_kind: Some(resolve::WorkKind::Book),
            expression_kind: Some(resolve::ExpressionKind::Narration),
            media_kind: Some(resolve::MediaKind::Audio),
            language: None,
            abridgement: Some(resolve::Abridgement::Unknown),
            title: (*title).into(),
            subtitle: None,
            published_at: None,
            duration_minutes: Some(320),
            categories: None,
            identifiers: Vec::new(),
            credits: vec![
                ("Ann Author".into(), resolve::CreditRole::Author, None),
                ("Ned Reader".into(), resolve::CreditRole::Narrator, None),
            ],
            series: Vec::new(),
            parent_product_id: None,
            store_ids: Vec::new(),
        };
        let plan = store
            .record_listing(
                &resolve::Listing::from_draft(&draft).unwrap(),
                &resolve::HoldingDraft {
                    holder: resolve::Holder::Patron(owner.id),
                    entitlement: resolve::Entitlement::Own,
                    access: Some(resolve::HoldingAccess::Available),
                    purchased_at: None,
                },
            )
            .await
            .unwrap();
        editions.push(plan.listing.edition_id);
    }
    (store, editions)
}

/// Both steps with no pause, for `max` editions a turn.
fn opts(max: usize) -> EditionMatchOptions {
    EditionMatchOptions {
        min_interval: Duration::ZERO,
        ..EditionMatchOptions::paced(Some(90), max)
    }
}

async fn turn(
    store: &LibraryStore,
    providers: &Known,
    max: usize,
    scope: EditionMatchScope<'_>,
    after: Option<&str>,
) -> EditionMatchTurn {
    let done = match_editions(store, &[], providers, &opts(max), scope, after, &|| false).await;
    assert!(done.failure.is_none(), "{:?}", done.failure);
    done
}

/// The book gets its ASIN and the details of that match, then the ones the
/// match left open from a second ask.
#[tokio::test]
async fn an_uploaded_book_is_matched_and_filled_without_an_account() {
    let (store, editions) = uploads(&[ASIN]).await;
    let providers = Known::new(&["catalog"]);
    let done = turn(&store, &providers, 5, EditionMatchScope::Library, None).await;
    assert_eq!((done.asked, done.unanswered, done.filled), (1, 0, 1));
    assert_eq!(done.next, None);
    assert_eq!(
        done.matched,
        [MatchedEdition {
            edition_id: editions[0].clone(),
            imported: true,
        }]
    );
    let book = store
        .enrich_candidates_of(&editions)
        .await
        .unwrap()
        .remove(0);
    assert_eq!(book.asin.as_deref(), Some(ASIN));
    assert_eq!(book.authors.as_deref(), Some("Ann Author"));
    assert_eq!(book.narrators.as_deref(), Some("Ned Reader"));
    assert_eq!(book.description.as_deref(), Some("A blurb"));
    assert_eq!(book.language.as_deref(), Some("eng"));
    assert_eq!(
        providers.take_asks(),
        [format!("lookup:{ASIN}"), format!("search:{ASIN}")]
    );
}

/// A turn stops at its limit and the next goes on after it, over several
/// pages, until every edition was asked about once.
#[tokio::test]
async fn turns_go_on_where_the_last_one_stopped() {
    let titles = [
        "B00NONE001",
        "B00NONE002",
        "B00NONE003",
        "B00NONE004",
        "B00NONE005",
    ];
    let (store, _) = uploads(&titles).await;
    let providers = Known::new(&["catalog"]);
    let mut after = None;
    let mut turns = Vec::new();
    loop {
        let done = turn(
            &store,
            &providers,
            2,
            EditionMatchScope::Library,
            after.as_deref(),
        )
        .await;
        turns.push(done.asked);
        match done.next {
            Some(next) => after = Some(next),
            None => break,
        }
    }
    assert_eq!(turns, [2, 2, 1]);
    let mut asks = providers.take_asks();
    asks.sort();
    let mut expected: Vec<String> = titles
        .iter()
        .flat_map(|title| [format!("lookup:{title}"), format!("search:{title}")])
        .collect();
    expected.sort();
    assert_eq!(asks, expected);
    // All of them wait for their retry now.
    let again = turn(&store, &providers, 2, EditionMatchScope::Library, None).await;
    assert_eq!((again.asked, again.next), (0, None));
    // Another provider may know them, so it is not made to wait.
    let more = Known::new(&["catalog", "audnexus"]);
    let again = turn(&store, &more, 9, EditionMatchScope::Library, None).await;
    assert_eq!(again.asked, titles.len());
}

/// A batch's match leaves the rest of the library alone, a page at a time.
#[tokio::test]
async fn a_scope_of_editions_covers_only_those() {
    let titles = ["B00NONE001", "B00NONE002", "B00NONE003", "B00NONE004"];
    let (store, editions) = uploads(&titles).await;
    let providers = Known::new(&["catalog"]);
    let scope = [
        editions[3].clone(),
        editions[0].clone(),
        editions[1].clone(),
        editions[0].clone(),
        "gone".to_string(),
    ];
    let done = turn(
        &store,
        &providers,
        9,
        EditionMatchScope::Editions(&scope),
        None,
    )
    .await;
    assert_eq!((done.asked, done.next), (3, None));
    let asks = providers.take_asks();
    assert!(
        !asks.iter().any(|ask| ask.contains("B00NONE003")),
        "{asks:?}"
    );
}

/// Books no provider answered about are not made to wait for a retry.
#[tokio::test]
async fn an_outage_is_not_recorded_as_an_answer() {
    let (store, _) = uploads(&["B00NONE001", "B00NONE002"]).await;
    let mut providers = Known::new(&["catalog"]);
    providers.down = 1;
    let done = turn(&store, &providers, 9, EditionMatchScope::Library, None).await;
    assert_eq!((done.asked, done.unanswered), (2, 2));
    providers.down = 0;
    let done = turn(&store, &providers, 9, EditionMatchScope::Library, None).await;
    assert_eq!((done.asked, done.unanswered), (2, 0));
}

/// After a few editions nobody answered about, the turn ends: an outage
/// costs a few timeouts, not one per book.
#[tokio::test]
async fn an_outage_ends_the_turn() {
    let titles = [
        "B00NONE001",
        "B00NONE002",
        "B00NONE003",
        "B00NONE004",
        "B00NONE005",
    ];
    let (store, _) = uploads(&titles).await;
    let mut providers = Known::new(&["audnexus", "catalog"]);
    providers.down = 2;
    let done = turn(&store, &providers, 9, EditionMatchScope::Library, None).await;
    assert_eq!((done.asked, done.unanswered), (3, 3));
    assert!(done.silent && done.next.is_some());
}

/// A book asked about while one of two providers failed waits for a retry
/// like any other; a shorter one, which `enrich_attempts` covers.
#[tokio::test]
async fn an_ask_one_provider_failed_waits_too() {
    let (store, _) = uploads(&["B00NONE001"]).await;
    let mut providers = Known::new(&["audnexus", "catalog"]);
    providers.down = 1;
    for asked in [1, 0] {
        let done = turn(&store, &providers, 9, EditionMatchScope::Library, None).await;
        assert_eq!((done.asked, done.unanswered), (asked, 0));
    }
}

/// A provider that asks for a pause ends the turn before the edition, which
/// is not recorded, so the next turn goes on with it.
#[tokio::test]
async fn a_pause_ends_the_turn_and_keeps_the_place() {
    let (store, _) = uploads(&["B00NONE001"]).await;
    let mut providers = Known::new(&["audnexus", "catalog"]);
    providers.down = 1;
    providers.pause = Some(Duration::from_secs(90));
    for fill_gaps in [false, true] {
        let opts = EditionMatchOptions {
            match_min_confidence: (!fill_gaps).then_some(90),
            fill_gaps,
            ..opts(9)
        };
        let scope = EditionMatchScope::Library;
        let done = match_editions(&store, &[], &providers, &opts, scope, None, &|| false).await;
        assert_eq!((done.asked, done.pause), (0, providers.pause));
        assert_eq!(done.next.as_deref(), Some(""));
    }
    providers.down = 0;
    let done = turn(&store, &providers, 9, EditionMatchScope::Library, None).await;
    assert_eq!((done.asked, done.pause), (1, None));
}

/// A provider that answers while another asks for a pause fills what it
/// knows; the turn still ends there, since the other may know the rest.
#[tokio::test]
async fn a_pause_beside_a_fill_keeps_the_place_too() {
    let (store, editions) = uploads(&[ASIN]).await;
    let mut providers = Known::new(&["audnexus", "catalog"]);
    providers.down = 1;
    providers.pause = Some(Duration::from_secs(90));
    let opts = EditionMatchOptions {
        match_min_confidence: None,
        ..opts(9)
    };
    let scope = EditionMatchScope::Library;
    let done = match_editions(&store, &[], &providers, &opts, scope, None, &|| false).await;
    assert_eq!((done.filled, done.pause), (1, providers.pause));
    assert_eq!(done.next.as_deref(), Some(""));
    let book = store.enrich_candidates_of(&editions).await.unwrap();
    assert_eq!(book[0].language.as_deref(), Some("eng"));
}

/// A match one provider finds while another asks for a pause is kept, and
/// the turn still ends with the pause.
#[tokio::test]
async fn a_pause_beside_a_match_keeps_both() {
    let (store, _) = uploads(&[ASIN]).await;
    let mut providers = Known::new(&["audnexus", "catalog"]);
    providers.down = 1;
    providers.pause = Some(Duration::from_secs(90));
    let scope = EditionMatchScope::Library;
    let done = match_editions(&store, &[], &providers, &opts(9), scope, None, &|| false).await;
    assert_eq!((done.matched.len(), done.pause), (1, providers.pause));
    assert_eq!(done.next.as_deref(), Some(""));
}

/// A lower bar asks again about the books a higher one left unmatched.
#[tokio::test]
async fn another_confidence_asks_again() {
    let (store, _) = uploads(&["B00NONE001"]).await;
    let providers = Known::new(&["catalog"]);
    for (confidence, asked) in [(90, 1), (90, 0), (70, 1)] {
        let opts = EditionMatchOptions {
            match_min_confidence: Some(confidence),
            fill_gaps: false,
            ..opts(9)
        };
        let scope = EditionMatchScope::Library;
        let done = match_editions(&store, &[], &providers, &opts, scope, None, &|| false).await;
        assert_eq!(done.asked, asked, "at {confidence}");
    }
}

/// The ASIN a match finds may belong to another edition already. It stays
/// there, and the same match is not made again on every run.
#[tokio::test]
async fn a_match_whose_asin_is_taken_is_not_repeated() {
    let (store, _) = uploads(&[ASIN]).await;
    store
        .upsert_account("audible", "acct", "us", None, true, "audible")
        .await
        .unwrap();
    let mut sold = NewBook::minimal(ASIN, "acct", "us", "Sold on Audible");
    sold.plugin_key = "audible".into();
    sold.source = "audible".into();
    sold.asin = Some(ASIN.into());
    store.upsert_book(&sold).await.unwrap();
    let providers = Known::new(&["catalog"]);
    let match_only = EditionMatchOptions {
        fill_gaps: false,
        ..opts(9)
    };
    for matched in [1, 0] {
        let done = match_editions(
            &store,
            &[],
            &providers,
            &match_only,
            EditionMatchScope::Library,
            None,
            &|| false,
        )
        .await;
        assert_eq!(done.matched.len(), matched);
    }
}

/// With no provider nothing is asked, and a stopped turn says it is not
/// done.
#[tokio::test]
async fn no_provider_ends_a_turn_and_a_stop_leaves_the_rest() {
    let (store, _) = uploads(&[ASIN]).await;
    let none = Known::new(&[]);
    let done = turn(&store, &none, 9, EditionMatchScope::Library, None).await;
    assert_eq!((done.asked, done.next), (0, None));
    let providers = Known::new(&["catalog"]);
    let stopped = match_editions(
        &store,
        &[],
        &providers,
        &opts(9),
        EditionMatchScope::Library,
        None,
        &|| true,
    )
    .await;
    assert_eq!((stopped.asked, stopped.next.as_deref()), (0, Some("")));
    assert!(providers.take_asks().is_empty());
}

/// [`Known`], beside a scan that confirms every work while it is asked the
/// way `during` names (`lookup` or `search`).
struct Confirming<'a> {
    /// Who answers.
    known: Known,
    /// The library whose works are confirmed.
    store: &'a LibraryStore,
    /// The kind of ask the confirmation falls into.
    during: &'a str,
}

impl Confirming<'_> {
    async fn vouch(&self, vouched: bool) {
        use sea_orm::ConnectionTrait as _;
        let sql = format!("UPDATE works SET vouched = {}", i64::from(vouched));
        self.store.db().execute_unprepared(&sql).await.unwrap();
    }
}

#[async_trait]
impl MetadataProviders for Confirming<'_> {
    fn provider_keys(&self) -> Vec<String> {
        self.known.provider_keys()
    }

    async fn lookup(&self, params: &MetadataLookupParams) -> MetadataAnswer {
        if self.during == "lookup" {
            self.vouch(true).await;
        }
        self.known.lookup(params).await
    }

    async fn search(&self, params: &MetadataSearchParams) -> MetadataAnswer {
        if self.during == "search" {
            self.vouch(true).await;
        }
        self.known.search(params).await
    }

    async fn chapters(&self, params: &MetadataChaptersParams) -> ChaptersAnswer {
        self.known.chapters(params).await
    }
}

/// What a search led by outside word found, or did not, counts for nothing
/// once the library vouches for the work: the next turn asks again.
#[tokio::test]
async fn a_book_confirmed_during_an_ask_is_asked_about_again() {
    for (title, during) in [
        (ASIN, "lookup"),
        ("B00NONE001", "lookup"),
        ("B00NONE001", "search"),
    ] {
        let (store, _) = uploads(&[title]).await;
        let providers = Confirming {
            known: Known::new(&["catalog"]),
            store: &store,
            during,
        };
        providers.vouch(false).await;
        let run = || async {
            let scope = EditionMatchScope::Library;
            let done =
                match_editions(&store, &[], &providers, &opts(5), scope, None, &|| false).await;
            assert!(done.failure.is_none(), "{:?}", done.failure);
            (done, providers.known.take_asks())
        };
        let (first, _) = run().await;
        assert_eq!((first.asked, first.matched.len()), (1, 0), "{title}");
        let (second, asks) = run().await;
        let again = format!("{during}:{title}");
        assert!(asks.contains(&again), "{title} {during}: {asks:?}");
        assert_eq!(second.matched.len(), usize::from(title == ASIN));
        let (_, asks) = run().await;
        assert!(asks.is_empty(), "{title} {during}: {asks:?}");
    }
}

/// Stores alone match a book, for a library with no metadata provider, and
/// the attempt remembers which stores were asked.
#[tokio::test]
async fn stores_alone_match_a_book() {
    use crate::catalog_search::tests::DetailStore;
    use bookclerk_source::CatalogHit;

    const TITLE: &str = "The Long Road";
    let (library, editions) = uploads(&[TITLE, "Unknown Elsewhere"]).await;
    let calls = Arc::new(Mutex::new(Vec::new()));
    let credit = |name: &str, role| Credit {
        name: name.into(),
        role,
        ..Credit::default()
    };
    let store: Arc<dyn ContentSource> = Arc::new(DetailStore {
        id: "bigstore",
        by_isbn: false,
        by_product_id: false,
        by_asin: true,
        answer: None,
        fails: false,
        hangs: false,
        calls: calls.clone(),
        listed: vec![CatalogHit {
            product_id: ASIN.into(),
            title: TITLE.into(),
            length_minutes: Some(320),
            media_kind: bookclerk_source::records::MediaKind::Audio,
            credits: vec![
                credit("Ann Author", CreditRole::Author),
                credit("Ned Reader", CreditRole::Narrator),
            ],
            identifiers: vec![Identifier {
                scheme: IdentifierScheme::Asin,
                value: ASIN.into(),
                marketplace: None,
            }],
            ..CatalogHit::default()
        }],
    });
    let stores = [store];
    let nobody = Known::new(&[]);
    let scope = EditionMatchScope::Library;
    let done = match_editions(&library, &stores, &nobody, &opts(5), scope, None, &|| false).await;
    assert!(done.failure.is_none(), "{:?}", done.failure);
    assert_eq!(done.asked, 2);
    assert_eq!(done.filled, 0, "a store fills no gaps");
    let matched: Vec<_> = done.matched.iter().map(|m| m.edition_id.as_str()).collect();
    assert_eq!(matched, [editions[0].as_str()]);
    let books = library.enrich_candidates_of(&editions[..1]).await.unwrap();
    assert_eq!(books[0].asin.as_deref(), Some(ASIN));
    assert!(nobody.take_asks().is_empty());

    // The one without a match waits, until another store can answer.
    calls.lock().unwrap().clear();
    let again = match_editions(&library, &stores, &nobody, &opts(5), scope, None, &|| false).await;
    assert_eq!(again.asked, 0);
    assert!(calls.lock().unwrap().is_empty());
    let other: [Arc<dyn ContentSource>; 1] = [Arc::new(DetailStore {
        id: "otherstore",
        by_isbn: false,
        by_product_id: false,
        by_asin: true,
        answer: None,
        fails: false,
        hangs: false,
        calls,
        listed: Vec::new(),
    })];
    let asked = match_editions(&library, &other, &nobody, &opts(5), scope, None, &|| false).await;
    assert_eq!(asked.asked, 1);
}
