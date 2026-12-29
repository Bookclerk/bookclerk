use bookclerk_resolve::{ExpressionKind, WorkFormat, WorkKind};

use super::*;

#[test]
fn delayed_refresh_replies_respect_the_highest_committed_revision() {
    let mut history = BrowseHistory::default();
    let changes = || Some(vec!["work".to_owned()]);
    history.record(1, changes());
    // Even a split refresh, which supplies no usable delta, advances the window.
    let latest = BROWSE_REVISION_WINDOW + 2;
    history.record(latest, None);
    assert!(history.changes.is_empty());
    for late in (1..latest).rev() {
        history.record(late, changes());
    }
    assert_eq!(
        history.changes.first_key_value().map(|(key, _)| *key),
        Some(3)
    );
    assert_eq!(
        history.changes.len(),
        usize::try_from(BROWSE_REVISION_WINDOW - 1).unwrap()
    );
    assert_eq!(
        reconcile_browse_revision("scope.2", "scope", latest - 1, &history.changes),
        BrowseRevisionDecision::Changed(vec!["work".into()])
    );
    assert_eq!(
        reconcile_browse_revision("scope.1", "scope", latest - 1, &history.changes),
        BrowseRevisionDecision::Replace
    );
    assert_eq!(
        reconcile_browse_revision("scope.2", "scope", latest, &history.changes),
        BrowseRevisionDecision::Replace
    );
}

/// Genre text is split the way stores list it: a `;` list keeps a
/// category's own comma, a plain comma list splits on commas, and `&`
/// or `/` never split.
#[test]
fn genre_labels_keep_a_store_category_with_a_comma_whole() {
    let audible = "Mystery, Thriller & Suspense; Thriller & Suspense; Suspense";
    assert_eq!(
        genre_labels(audible).collect::<Vec<_>>(),
        [
            "Mystery, Thriller & Suspense",
            "Thriller & Suspense",
            "Suspense"
        ]
    );
    assert_eq!(
        genre_labels("Classics, Fiction").collect::<Vec<_>>(),
        ["Classics", "Fiction"]
    );
    assert_eq!(
        genre_labels("Fiction | Fantasy > Epic").collect::<Vec<_>>(),
        ["Fiction", "Fantasy", "Epic"]
    );
    assert_eq!(
        genre_labels(" Science Fiction & Fantasy ;; Biographies/Memoirs ").collect::<Vec<_>>(),
        ["Science Fiction & Fantasy", "Biographies/Memoirs"]
    );
    assert_eq!(genre_labels("  ").count(), 0);
}

/// A store label written in a filter or rule keys the pieces the index
/// stores: a ladder's last piece, each label of a list.
#[test]
fn genre_label_keys_follow_the_index_split() {
    assert_eq!(genre_label_keys("Dreamlike Houses"), ["dreamlike houses"]);
    assert_eq!(
        genre_label_keys("Unlisted A > Unlisted B"),
        ["unlisted a > unlisted b", "unlisted b"]
    );
    assert_eq!(
        genre_label_keys("A > B; C > D | B"),
        ["a > b; c > d | b", "b", "d"]
    );
    // A lone label keeps its comma; a plain list adds each label.
    assert_eq!(
        genre_label_keys("Unlisted A, Unlisted B"),
        ["unlisted a, unlisted b", "unlisted a", "unlisted b"]
    );
    assert_eq!(
        genre_label_keys("A > B; Unlisted C, Unlisted D"),
        [
            "a > b; unlisted c, unlisted d",
            "b",
            "unlisted c, unlisted d"
        ]
    );
    assert!(genre_label_keys("  ").is_empty());
}

/// Genre values are vocabulary concepts with their ancestors, keyed by
/// id; a ladder keeps its context, labels no concept matches are left
/// out, and a filter value names a concept by id or label.
#[test]
fn genre_values_are_concepts_with_their_ancestors() {
    let values = genre_facet_values([
        "Science Fiction & Fantasy > Fantasy > Epic; Audiobooks",
        "Totally Unknown Shelf",
    ]);
    let keys: Vec<&str> = values.iter().map(|(k, _)| k.as_str()).collect();
    assert_eq!(keys, ["epic-fantasy", "fantasy"]);
    assert_eq!(values[0].1, "Epic Fantasy");
    assert!(genre_facet_values([None::<&str>].into_iter().flatten()).is_empty());
    assert_eq!(
        facet_filter_keys(WorkFacet::Genre, "Epic Fantasy"),
        ["epic-fantasy"]
    );
    assert_eq!(facet_filter_keys(WorkFacet::Genre, "Kids"), ["children"]);
    let composite = facet_filter_keys(WorkFacet::Genre, "Science Fiction & Fantasy");
    assert!(composite.len() >= 2, "{composite:?}");
    assert!(composite.iter().any(|k| k == "science-fiction"));
    assert!(composite.iter().any(|k| k == "fantasy"));
    assert!(facet_filter_keys(WorkFacet::Genre, "Epic").contains(&"epic-fantasy".to_owned()));
    assert_eq!(
        facet_filter_keys(WorkFacet::Genre, "Mystery-ish"),
        ["mystery-ish"]
    );
    assert_eq!(
        facet_filter_keys(WorkFacet::Author, "Epic Fantasy"),
        ["epic fantasy"]
    );
}

/// A catalog item's metadata reads as the page index keys a held
/// work's: people split on commas, genres on `;`, keys case-folded,
/// and only a store's explicit mark counts as explicit.
#[test]
fn a_catalog_item_is_judged_by_its_own_metadata() {
    let item = UnheldItem {
        authors: Some("Ann Writer, Bo Pen"),
        narrators: Some("Cy Voice"),
        series: Some(" The Long Road "),
        genres: Some("Fantasy; Children"),
        is_explicit: None,
    };
    let scope = |include: &[(WorkFacet, &str)], exclude: &[(WorkFacet, &str)]| WorkScope {
        include: include.iter().map(|(f, v)| (*f, facet_key(v))).collect(),
        exclude: exclude.iter().map(|(f, v)| (*f, facet_key(v))).collect(),
        owner: None,
    };
    assert!(WorkScope::default().admits_unheld(&item));
    assert!(scope(&[(WorkFacet::Genre, "CHILDREN")], &[]).admits_unheld(&item));
    assert!(scope(&[(WorkFacet::Series, "the long road")], &[]).admits_unheld(&item));
    assert!(!scope(&[(WorkFacet::Genre, "Mystery")], &[]).admits_unheld(&item));
    assert!(!scope(&[], &[(WorkFacet::Narrator, "cy voice")]).admits_unheld(&item));
    assert!(!scope(&[], &[(WorkFacet::Author, "Bo Pen")]).admits_unheld(&item));
    // A label no concept matches is still there to hide by.
    let spicy = UnheldItem {
        genres: Some("Fantasy; Spicy Shelf"),
        ..item
    };
    assert!(!scope(&[], &[(WorkFacet::GenreLabel, "spicy shelf")]).admits_unheld(&spicy));
    assert!(scope(&[], &[(WorkFacet::GenreLabel, "spicy shelf")]).admits_unheld(&item));
    // Library tags and collections never match an item the library
    // does not hold.
    assert!(scope(&[], &[(WorkFacet::Tag, "kids")]).admits_unheld(&item));
    assert!(!scope(&[(WorkFacet::Collection, "Kids")], &[]).admits_unheld(&item));
    let hide = scope(&[], &[(WorkFacet::Explicit, "explicit")]);
    assert!(hide.admits_unheld(&item), "no flag stays visible");
    assert!(hide.admits_unheld(&UnheldItem {
        is_explicit: Some(false),
        ..item
    }));
    assert!(!hide.admits_unheld(&UnheldItem {
        is_explicit: Some(true),
        ..item
    }));
}

#[test]
fn sort_titles_drop_one_leading_article() {
    assert_eq!(sort_title("The Hobbit"), "hobbit");
    assert_eq!(sort_title("A Wizard of Earthsea"), "wizard of earthsea");
    assert_eq!(
        sort_title("An Instance of the Fingerpost"),
        "instance of the fingerpost"
    );
    assert_eq!(sort_title("The"), "the");
    assert_eq!(sort_title("Theory of Everything"), "theory of everything");
}

#[test]
fn cursors_round_trip_and_reject_garbage() {
    let cursor = WorkCursor {
        sort: WorkSort::Author,
        key: "le guin, ursula".into(),
        title: Some("left hand of darkness".into()),
        work_id: "w1".into(),
    };
    assert_eq!(WorkCursor::decode(&cursor.encode()).unwrap(), cursor);
    assert!(WorkCursor::decode("not a cursor!").is_err());
    assert!(
        WorkCursor::decode("e30").is_err(),
        "an empty object is not a cursor"
    );
}

fn work(id: &str) -> works::Model {
    works::Model {
        vouched: 1,
        id: id.into(),
        kind: "book".into(),
        title: "The Dispossessed".into(),
        match_key: String::new(),
        parent_work_id: None,
        description: None,
        subjects: None,
        categories: None,
        cover_url: None,
        text_version: None,
        created_at: "2026-01-01T00:00:00Z".into(),
        updated_at: "2026-01-01T00:00:00Z".into(),
    }
}

fn edition(id: &str, media: &str, cover: bool) -> editions::Model {
    editions::Model {
        id: id.into(),
        expression_id: "x1".into(),
        media_kind: media.into(),
        title: "The Dispossessed".into(),
        subtitle: None,
        published_at: None,
        duration_minutes: None,
        cover_url: cover.then(|| format!("https://img.example/{id}.jpg")),
        created_at: "2026-01-01T00:00:00Z".into(),
        updated_at: "2026-01-01T00:00:00Z".into(),
        enrich_source: None,
        enrich_confidence: None,
        enrich_updated_at: None,
    }
}

fn holding(id: &str, listing: &str, at: &str) -> holdings::Model {
    holdings::Model {
        id: id.into(),
        listing_id: listing.into(),
        holder: format!("account:{id}"),
        holder_kind: "account".into(),
        plugin_key: Some("p".into()),
        account_id: Some(id.into()),
        node_id: None,
        user_id: None,
        entitlement: "purchase".into(),
        access: "available".into(),
        purchased_at: None,
        seen_pass: None,
        vouched: 1,
        share_ref: None,
        share_title: None,
        share_digest: None,
        delivered_digest: None,
        delivered_at: None,
        refused_digest: None,
        refused_at: None,
        created_at: at.into(),
        updated_at: at.into(),
    }
}

fn acquisition(edition: &str, status: AcquireStatus) -> edition_acquisitions::Model {
    edition_acquisitions::Model {
        edition_id: edition.into(),
        status: status.as_str().into(),
        storage_key: None,
        error_message: None,
        holding_id: "t".into(),
        updated_at: "2026-01-01T00:00:00Z".into(),
        pdf_status: AcquireStatus::NotAcquired.as_str().into(),
        pdf_storage_key: None,
        pdf_holding_id: None,
        announce_round: String::new(),
    }
}

#[test]
fn a_work_without_holdings_keeps_an_unheld_row() {
    let inputs = WorkRowInputs {
        work: Some(work("w1")),
        editions: vec![edition("e1", "audio", true)],
        listing_editions: HashMap::from([("l1".into(), "e1".into())]),
        ..WorkRowInputs::default()
    };
    let row = build_work_row(&inputs, "now").expect("an unheld work keeps its fence row");
    assert_eq!(row.holding_count, 0);
    assert_eq!(row.added_at, work("w1").created_at);
    assert_eq!(build_work_row(&WorkRowInputs::default(), "now"), None);
}

#[test]
fn a_row_sums_the_works_editions_and_holdings() {
    let inputs = WorkRowInputs {
        work: Some(work("w1")),
        editions: vec![
            edition("e1", "ebook", true),
            edition("e2", "audio", true),
            edition("e3", "audio", false),
        ],
        listing_editions: HashMap::from([
            ("l1".into(), "e1".into()),
            ("l2".into(), "e2".into()),
            ("l3".into(), "e3".into()),
        ]),
        listings: Vec::new(),
        holdings: vec![
            holding("h1", "l1", "2026-02-01T00:00:00Z"),
            holding("h2", "l2", "2026-03-01T00:00:00Z"),
            holding("h3", "gone", "2026-04-01T00:00:00Z"),
        ],
        authors: vec!["Ursula K. Le Guin".into()],
        first_author_sort: Some("Le Guin, Ursula K.".into()),
        series: Some(("Hainish Cycle".into(), Some("6".into()))),
        acquisitions: vec![
            acquisition("e1", AcquireStatus::Error),
            acquisition("e2", AcquireStatus::Queued),
        ],
        tags: Vec::new(),
        collections: Vec::new(),
        expression_kinds: HashMap::from([("x1".into(), ExpressionKind::Narration)]),
    };
    let row = build_work_row(&inputs, "now").unwrap();
    assert_eq!(row.sort_title, "dispossessed");
    assert_eq!(row.formats, "audiobook,ebook");
    assert_eq!(row.held_formats, "audiobook:queued:0,ebook:error:1");
    assert_eq!(
        row.acquire_status, "queued",
        "queued is further than a failure"
    );
    assert_eq!(row.edition_count, 3);
    assert_eq!(
        row.holding_count, 2,
        "a holding of an unknown listing is not counted"
    );
    assert_eq!(row.added_at, "2026-03-01T00:00:00Z");
    assert_eq!(
        row.cover_edition_id.as_deref(),
        Some("e2"),
        "held audio with a cover"
    );
    assert_eq!(row.authors.as_deref(), Some("Ursula K. Le Guin"));
    assert_eq!(row.sort_author, "le guin, ursula k.");
    assert_eq!(row.series.as_deref(), Some("Hainish Cycle"));
    assert_eq!(row.series_position.as_deref(), Some("6"));
    assert_eq!(row.refreshed_at, "now");
    assert_eq!(
        row.acquirable_editions, 1,
        "the failed held edition can be acquired again; the queued one is on its way \
             and the unheld one is not the patron's"
    );
}

#[test]
fn a_row_tells_the_formats_the_library_has_from_those_that_exist() {
    let mut comic = edition("e4", "ebook", false);
    comic.expression_id = "x-comic".into();
    let mut inputs = WorkRowInputs {
        work: Some(work("w1")),
        editions: vec![
            edition("e1", "audio", false),
            edition("e2", "ebook", false),
            edition("e3", "print", false),
            comic,
        ],
        expression_kinds: HashMap::from([
            ("x1".into(), ExpressionKind::Narration),
            ("x-comic".into(), ExpressionKind::Graphic),
        ]),
        listing_editions: HashMap::from([("l1".into(), "e1".into())]),
        holdings: vec![holding("h1", "l1", "2026-02-01T00:00:00Z")],
        // Its holding ended, but the file is still in the library.
        acquisitions: vec![
            acquisition("e2", AcquireStatus::Acquired),
            acquisition("e3", AcquireStatus::Error),
        ],
        ..WorkRowInputs::default()
    };
    let row = build_work_row(&inputs, "now").unwrap();
    assert_eq!(row.formats, "audiobook,ebook,comic,print");
    assert_eq!(
        row.held_formats,
        "audiobook:not_acquired:1,ebook:acquired:0"
    );

    // Whatever a show's episodes come as, it is a podcast.
    inputs.work = inputs.work.map(|mut w| {
        w.kind = "podcast".into();
        w
    });
    let row = build_work_row(&inputs, "now").unwrap();
    assert_eq!(row.formats, "podcast");
    assert_eq!(row.held_formats, "podcast:acquired:1");
}

#[test]
fn an_acquired_edition_wins_the_cover() {
    let inputs = WorkRowInputs {
        work: Some(work("w1")),
        editions: vec![edition("e1", "ebook", true), edition("e2", "audio", true)],
        listing_editions: HashMap::from([("l1".into(), "e1".into()), ("l2".into(), "e2".into())]),
        holdings: vec![
            holding("h1", "l1", "2026-02-01T00:00:00Z"),
            holding("h2", "l2", "2026-02-01T00:00:00Z"),
        ],
        acquisitions: vec![acquisition("e1", AcquireStatus::Acquired)],
        ..WorkRowInputs::default()
    };
    let row = build_work_row(&inputs, "now").unwrap();
    assert_eq!(row.cover_edition_id.as_deref(), Some("e1"));
    assert_eq!(row.acquire_status, "acquired");
    assert_eq!(
        row.acquirable_editions, 1,
        "the held audio edition beside the acquired ebook is still to acquire"
    );
    assert_eq!(row.authors, None);
    assert_eq!(row.sort_author, "");
}

fn listing(id: &str, edition: &str, length: Option<i64>) -> store_listings::Model {
    store_listings::Model {
        vouched: 1,
        id: id.into(),
        plugin_key: "p".into(),
        marketplace: "us".into(),
        product_id: id.into(),
        edition_id: edition.into(),
        title: "The Dispossessed".into(),
        categories: None,
        subtitle: None,
        authors: None,
        narrators: None,
        series: None,
        series_index: None,
        series_product_id: None,
        description: None,
        publisher: None,
        published_at: None,
        length_minutes: length,
        language: None,
        cover_url: None,
        url: None,
        rating_overall: None,
        rating_count: None,
        is_abridged: None,
        is_explicit: None,
        observed_at: "2026-01-01T00:00:00Z".into(),
        created_at: "2026-01-01T00:00:00Z".into(),
        updated_at: "2026-01-01T00:00:00Z".into(),
    }
}

#[test]
fn a_large_coverless_podcast_examines_each_listing_once() {
    let mut editions = Vec::new();
    let mut listings = Vec::new();
    for batch in 0..2 {
        for n in 0..2_500 {
            let id = format!("ep-{batch}-{n:04}");
            editions.push(edition(&id, "audio", false));
            listings.push(listing(&id, &id, None));
        }
        let mut examined = 0;
        assert_eq!(
            cover_edition(
                &editions,
                listings.iter().inspect(|_| examined += 1),
                &HashSet::new(),
                &HashMap::new()
            )
            .as_deref(),
            Some("ep-0-0000")
        );
        assert_eq!(examined, (batch + 1) * 2_500);
    }
}

#[test]
fn a_listing_cover_makes_its_edition_the_cover_edition() {
    let mut covered = listing("l2", "e2", None);
    covered.cover_url = Some("https://img.example/e2.jpg".into());
    let mut blank = listing("l1", "e1", None);
    blank.cover_url = Some("  ".into());
    let inputs = WorkRowInputs {
        work: Some(work("w1")),
        editions: vec![edition("e1", "audio", false), edition("e2", "audio", false)],
        listing_editions: HashMap::from([("l1".into(), "e1".into()), ("l2".into(), "e2".into())]),
        listings: vec![blank, covered],
        holdings: vec![
            holding("h1", "l1", "2026-02-01T00:00:00Z"),
            holding("h2", "l2", "2026-02-01T00:00:00Z"),
        ],
        ..WorkRowInputs::default()
    };
    let row = build_work_row(&inputs, "now").expect("row");
    assert_eq!(row.cover_edition_id.as_deref(), Some("e2"));
    let none = WorkRowInputs {
        listings: vec![listing("l1", "e1", None)],
        editions: vec![edition("e1", "audio", false)],
        ..inputs
    };
    assert_eq!(
        build_work_row(&none, "now")
            .expect("row")
            .cover_edition_id
            .as_deref(),
        // With no cover known, the best held edition is still named, so
        // a cover stored later (or the work's) shows without a refresh.
        Some("e1")
    );
}

#[test]
fn a_zero_edition_runtime_falls_back_to_the_listings() {
    let mut zero = edition("e1", "audio", false);
    zero.duration_minutes = Some(0);
    let inputs = WorkRowInputs {
        work: Some(work("w1")),
        editions: vec![zero],
        listing_editions: HashMap::from([("l1".into(), "e1".into())]),
        listings: vec![listing("l1", "e1", Some(600))],
        holdings: vec![holding("h1", "l1", "2026-02-01T00:00:00Z")],
        ..WorkRowInputs::default()
    };
    assert_eq!(build_work_row(&inputs, "now").unwrap().length_minutes, 600);
    let unknown = WorkRowInputs {
        listings: vec![listing("l1", "e1", Some(0))],
        ..inputs
    };
    assert_eq!(build_work_row(&unknown, "now").unwrap().length_minutes, 0);
}

#[test]
fn a_row_in_one_format_tells_of_that_format_alone() {
    let mut read = edition("e2", "ebook", false);
    read.expression_id = "x-text".into();
    let mut heard = edition("e1", "audio", false);
    heard.duration_minutes = Some(600);
    let inputs = WorkRowInputs {
        work: Some(work("w1")),
        editions: vec![heard, read],
        expression_kinds: HashMap::from([
            ("x1".into(), ExpressionKind::Narration),
            ("x-text".into(), ExpressionKind::Text),
        ]),
        listing_editions: HashMap::from([("l1".into(), "e1".into()), ("l2".into(), "e2".into())]),
        holdings: vec![
            holding("h1", "l1", "2026-02-01T00:00:00Z"),
            holding("h2", "l2", "2026-02-01T00:00:00Z"),
        ],
        acquisitions: vec![acquisition("e1", AcquireStatus::Acquired)],
        ..WorkRowInputs::default()
    };
    let row = LibraryWorkRow::from_model(build_work_row(&inputs, "now").unwrap()).unwrap();
    let told = |row: &LibraryWorkRow| {
        (
            row.acquire_status,
            row.acquirable_editions,
            row.length_minutes,
        )
    };
    let whole = (AcquireStatus::Acquired, 1, Some(600));
    assert_eq!(told(&row), whole);
    assert_eq!(
        told(&row.clone().in_format(WorkFormat::Audiobook)),
        (AcquireStatus::Acquired, 0, Some(600))
    );
    assert_eq!(
        told(&row.clone().in_format(WorkFormat::Ebook)),
        (AcquireStatus::NotAcquired, 1, None)
    );
    assert_eq!(told(&row.in_format(WorkFormat::Print)), whole);
}

#[test]
fn stored_rows_read_back_typed() {
    let model = library_work_rows::Model {
        work_id: "w1".into(),
        kind: "podcast".into(),
        title: "T".into(),
        sort_title: "t".into(),
        authors: None,
        sort_author: String::new(),
        series: None,
        series_position: None,
        cover_edition_id: None,
        formats: "podcast,comic,unknown".into(),
        held_formats: "podcast:downloading:2,comic:unknown:0,comic".into(),
        acquire_status: "downloading".into(),
        edition_count: 2,
        holding_count: -1,
        added_at: "a".into(),
        sort_series: "1".into(),
        length_minutes: 0,
        purchased_at: String::new(),
        refreshed_at: "r".into(),
        facets_ready: 1,
        acquirable_editions: -1,
    };
    let row = LibraryWorkRow::from_model(model.clone()).unwrap();
    assert_eq!(row.acquirable_editions, 0, "a negative count reads as none");
    assert_eq!(row.kind, WorkKind::Podcast);
    assert_eq!(row.formats, vec![WorkFormat::Podcast, WorkFormat::Comic]);
    assert_eq!(
        row.held_formats,
        [HeldFormat {
            format: WorkFormat::Podcast,
            acquire_status: AcquireStatus::Downloading,
            acquirable_editions: 2,
        }]
    );
    assert_eq!(row.acquire_status, AcquireStatus::Downloading);
    assert_eq!(row.holding_count, 0);
    let bad = library_work_rows::Model {
        kind: "film".into(),
        ..model
    };
    assert_eq!(LibraryWorkRow::from_model(bad), None);
}
