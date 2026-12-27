//! The stats routes through the daemon's router: a patron's own listening,
//! the patrons' together, the library's, and what may be set for them.

use bookclerk_library::models::{ReadingShelf, UserRole};
use bookclerk_library::{FieldEdit, OutsideSession, PlaybackMs, Review, UserStateEdit};
use chrono::{DateTime, Datelike, Days, TimeDelta, Utc};

use super::*;

/// Milliseconds in a minute.
const MINUTE: u64 = 60_000;

/// A moment `days` ago, at `hour` o'clock UTC.
fn ago(days: u64, hour: u32) -> DateTime<Utc> {
    Utc::now()
        .date_naive()
        .checked_sub_days(Days::new(days))
        .and_then(|day| day.and_hms_opt(hour, 0, 0))
        .unwrap()
        .and_utc()
}

/// Has `user` listen to `edition` for `minutes` from `from` on.
async fn heard(world: &World, user: i64, edition: &str, from: DateTime<Utc>, minutes: u64) {
    let written = world
        .store
        .record_outside_sessions(&[OutsideSession {
            source: "test",
            id: &format!("{user}-{edition}-{from}"),
            user_id: user,
            edition_id: edition,
            started_at: Some(from),
            ended_at: from + TimeDelta::minutes(i64::try_from(minutes).unwrap()),
            listened: PlaybackMs::new(minutes * MINUTE).unwrap(),
        }])
        .await
        .unwrap();
    assert_eq!(written, 1);
}

/// Sam's user id.
async fn sam_id(world: &World) -> i64 {
    world
        .store
        .get_portal_identity("test", "sam-ext")
        .await
        .unwrap()
        .unwrap()
        .user_id
        .unwrap()
}

/// The work of `edition`.
async fn work(world: &World, edition: &str) -> String {
    world
        .store
        .work_of_edition(edition)
        .await
        .unwrap()
        .expect("a work")
}

/// Puts `edition` on `user`'s finished books, yesterday, with `stars` when
/// they rated it.
async fn finish(world: &World, user: i64, edition: &str, stars: Option<f64>) {
    let edit = UserStateEdit {
        is_finished: Some(true),
        rating_overall: stars.map_or(FieldEdit::Keep, FieldEdit::Set),
        reading_status: FieldEdit::Set(ReadingShelf::Read),
        finished_on: FieldEdit::Set(ago(1, 0).date_naive().to_string()),
        ..UserStateEdit::default()
    };
    world
        .store
        .edit_user_title_state(user, &work(world, edition).await, &edit)
        .await
        .unwrap()
        .expect("a work");
}

/// Hides every book of `author` from Riley, or nothing.
async fn hide_from_riley(world: &World, author: Option<&str>) {
    use bookclerk_control_plane::{
        set_patron_scope, PatronScope, RuleEffect, ScopeField, ScopeRule,
    };
    let scope = author.map(|author| PatronScope {
        rules: vec![ScopeRule {
            effect: RuleEffect::Exclude,
            field: ScopeField::Author,
            value: author.into(),
        }],
        ..PatronScope::default()
    });
    set_patron_scope(&world.store, world.riley_id, scope)
        .await
        .unwrap();
}

/// `method uri` with a JSON `body`, as `cookie` or the operator.
async fn set(
    world: &World,
    method: Method,
    uri: &str,
    cookie: Option<&str>,
    body: Value,
) -> Answer {
    send(world, method, uri, cookie, Some(body), None).await
}

/// The successful answer of `GET uri`.
async fn read(world: &World, uri: &str, cookie: Option<&str>) -> Value {
    let answer = get(world, uri, cookie).await;
    assert_eq!(answer.status, StatusCode::OK, "{uri}: {}", answer.json());
    answer.json()
}

/// The titles an answer carries, by name.
fn titles(body: &Value) -> Vec<&str> {
    let mut titles: Vec<&str> = body["works"]
        .as_array()
        .unwrap()
        .iter()
        .map(|work| work["title"].as_str().unwrap())
        .collect();
    titles.sort_unstable();
    titles
}

/// A patron reads all their listening in the zone they ask for, against
/// the goal they set; a book they may no longer see counts but is not
/// named, and nobody else's listening is in it.
#[tokio::test]
async fn a_patron_reads_their_own_listening() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    let world = world().await;
    let riley = world.riley.as_str();
    let first = edition(&world, "B0STATS001", "First", "Ann Author", None).await;
    let second = edition(&world, "B0STATS002", "Second", "Bob Writer", None).await;

    let empty = read(&world, "/api/stats/me", Some(riley)).await;
    assert_eq!(empty["span"]["period"], "month");
    assert_eq!(empty["span"]["time_zone"], "UTC");
    assert_eq!(empty["listened_ms"], 0);
    assert_eq!(empty["days"], 30);
    assert_eq!(empty["works"], json!([]));

    heard(&world, world.riley_id, &first, ago(1, 12), 90).await;
    heard(&world, world.riley_id, &first, ago(2, 12), 30).await;
    heard(&world, world.riley_id, &second, ago(40, 23), 60).await;
    heard(&world, sam_id(&world).await, &first, ago(1, 12), 600).await;
    finish(&world, world.riley_id, &first, None).await;

    let month = read(&world, "/api/stats/me?period=month", Some(riley)).await;
    assert_eq!(month["listened_ms"], 120 * MINUTE);
    assert_eq!(month["listened_before_ms"], 60 * MINUTE);
    assert_eq!(month["days_listened"], 2);
    assert_eq!(month["current_run"]["days"], 2);
    assert_eq!(month["hours"][12], 90 * MINUTE);
    assert_eq!(month["hours"][13], 30 * MINUTE);
    assert_eq!(month["authors"][0]["name"], "Ann Author");
    assert_eq!(month["authors"][0]["listened_ms"], 120 * MINUTE);
    assert_eq!(month["finished"], 1);
    assert_eq!(month["records"]["sitting"]["listened_ms"], 90 * MINUTE);
    assert_eq!(titles(&month), ["First"]);

    let all = read(&world, "/api/stats/me?period=all", Some(riley)).await;
    assert_eq!(all["listened_ms"], 180 * MINUTE);
    assert_eq!(all["listened_before_ms"], Value::Null);
    assert_eq!(all["days"], 41);
    // An hour before midnight in UTC is the next morning in Auckland.
    let auckland = read(
        &world,
        "/api/stats/me?period=all&tz=Pacific/Auckland",
        Some(riley),
    )
    .await;
    assert_eq!(auckland["listened_ms"], 180 * MINUTE);
    assert_eq!(auckland["hours"][23], 0);
    assert_eq!(auckland["span"]["time_zone"], "Pacific/Auckland");

    for bad in ["period=decade", "tz=Mars/Olympus", "tz="] {
        let answer = get(&world, &format!("/api/stats/me?{bad}"), Some(riley)).await;
        assert_eq!(answer.status, StatusCode::BAD_REQUEST, "{bad}");
    }
    let operator = get(&world, "/api/stats/me", None).await;
    assert_eq!(operator.status, StatusCode::FORBIDDEN);

    let settings = set(
        &world,
        Method::PATCH,
        "/api/stats/settings",
        Some(riley),
        json!({"goal": {"kind": "hours", "target": 10}, "time_zone": "Europe/Paris"}),
    )
    .await;
    assert_eq!(settings.status, StatusCode::OK, "{}", settings.json());
    let year = read(&world, "/api/stats/me?period=year", Some(riley)).await;
    assert_eq!(year["span"]["time_zone"], "Europe/Paris", "the saved zone");
    assert_eq!(year["goal"]["kind"], "hours");
    assert_eq!(year["goal"]["target"], 10);
    if ago(40, 0).year() == Utc::now().year() {
        assert_eq!(year["year"]["listened_ms"], 180 * MINUTE);
    }

    hide_from_riley(&world, Some("Ann Author")).await;
    let hidden = read(&world, "/api/stats/me?period=all", Some(riley)).await;
    assert_eq!(hidden["listened_ms"], 180 * MINUTE, "the hours are theirs");
    assert_eq!(hidden["finished"], 1);
    assert_eq!(hidden["authors"].as_array().unwrap().len(), 1);
    assert_eq!(hidden["authors"][0]["name"], "Bob Writer");
    assert_eq!(hidden["records"]["sitting"]["work_id"], Value::Null);
    assert!(!hidden.to_string().contains("Ann Author"));
    assert_eq!(titles(&hidden), Vec::<&str>::new());
}

/// Patrons see each other's totals until one hides or the library turns it
/// off; places need their own switch as well, and a book outside the
/// reader's scope counts without being named.
#[tokio::test]
async fn patrons_share_their_stats_until_one_of_them_hides() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    let world = world().await;
    let (riley, sam) = (world.riley.as_str(), world.sam.as_str());
    let sam_id = sam_id(&world).await;
    let first = edition(&world, "B0STATS011", "First", "Ann Author", None).await;
    let second = edition(&world, "B0STATS012", "Second", "Bob Writer", None).await;
    cut(&world, &first, &[0, 600_000, 1_200_000]).await;
    heard(&world, world.riley_id, &first, ago(1, 12), 60).await;
    heard(&world, sam_id, &first, ago(2, 12), 120).await;
    // On the day they say they finished it, which tells no moment.
    heard(&world, sam_id, &second, ago(1, 9), 30).await;
    // Both are in the first book now.
    listened(&world, world.riley_id, &first, 1_300_000).await;
    listened(&world, sam_id, &first, 700_000).await;
    finish(&world, sam_id, &second, Some(5.0)).await;
    // Riley read it elsewhere: the library heard nothing of it.
    finish(&world, world.riley_id, &second, None).await;
    let uri = "/api/stats/patrons";

    let body = read(&world, uri, Some(riley)).await;
    assert_eq!(body["state"], "on");
    assert_eq!(body["notice"], true, "not answered yet");
    assert_eq!(body["patrons"].as_array().unwrap().len(), 2);
    let board = body["board"].as_array().unwrap();
    assert_eq!(board.len(), 2);
    assert_eq!(board[0]["user_id"], sam_id, "the most first");
    assert!(board[0]["listened_ms"].as_u64().unwrap() >= 150 * MINUTE);
    assert_eq!(board[0]["finished"], 1);
    assert_eq!(board[0]["new_authors"], 2);
    assert_eq!(body["now"].as_array().unwrap().len(), 2);
    let mine = |rows: &Value, user: i64| {
        rows.as_array()
            .unwrap()
            .iter()
            .find(|row| row["user_id"] == user)
            .cloned()
            .unwrap()
    };
    assert_eq!(mine(&body["now"], sam_id)["chapter"], 2);
    assert_eq!(mine(&body["now"], world.riley_id)["chapter"], 3);
    assert_eq!(body["together"].as_array().unwrap().len(), 1, "{body}");
    assert_eq!(body["together"][0]["places"]["safe_chapters"], 1);
    assert_eq!(body["together"][0]["edition_id"], first);
    let kinds: Vec<&str> = body["latest"]
        .as_array()
        .unwrap()
        .iter()
        .map(|event| event["kind"].as_str().unwrap())
        .collect();
    for kind in ["started", "finished"] {
        assert!(kinds.contains(&kind), "{kind}: {kinds:?}");
    }
    let finished = body["latest"]
        .as_array()
        .unwrap()
        .iter()
        .find(|event| event["kind"] == "finished")
        .unwrap();
    assert_eq!(
        finished["day"],
        ago(1, 0).date_naive().to_string(),
        "a day they wrote down, not a moment"
    );
    let elsewhere = body["latest"]
        .as_array()
        .unwrap()
        .iter()
        .find(|event| event["kind"] == "finished" && event["user_id"] == world.riley_id)
        .unwrap();
    assert_eq!(elsewhere["day"], finished["day"]);
    assert_ne!(elsewhere["at"], finished["at"], "the start of the day");
    assert!(!body.to_string().contains("rating"), "stars are private");
    assert_eq!(titles(&body), ["First", "Second"]);

    // Without places, totals stay and nobody's place shows.
    set(
        &world,
        Method::PATCH,
        "/api/sharing/library",
        None,
        json!({"places": false}),
    )
    .await;
    let body = read(&world, uri, Some(riley)).await;
    assert_eq!(body["together"], json!([]));
    assert_eq!(mine(&body["now"], sam_id)["chapter"], Value::Null);
    assert_eq!(body["board"].as_array().unwrap().len(), 2);
    set(
        &world,
        Method::PATCH,
        "/api/sharing/library",
        None,
        json!({"places": true}),
    )
    .await;

    // A book Riley may not see: the time counts, the book is not named.
    hide_from_riley(&world, Some("Bob Writer")).await;
    let body = read(&world, uri, Some(riley)).await;
    assert!(
        mine(&body["board"], sam_id)["listened_ms"]
            .as_u64()
            .unwrap()
            >= 150 * MINUTE
    );
    assert_eq!(titles(&body), ["First"]);
    let hidden = work(&world, &second).await;
    assert!(!body.to_string().contains(&hidden), "{body}");
    hide_from_riley(&world, None).await;

    // Sam hides: neither sees the other, and Sam is out of the totals.
    let answer = set(
        &world,
        Method::PATCH,
        "/api/sharing/me",
        Some(sam),
        json!({"stats": false}),
    )
    .await;
    assert_eq!(
        answer.json()["stats"],
        json!({"library": true, "me": false})
    );
    assert_eq!(
        answer.json()["places"],
        json!({"library": true, "me": true})
    );
    let body = read(&world, uri, Some(riley)).await;
    assert_eq!(body["board"].as_array().unwrap().len(), 1);
    assert_eq!(body["board"][0]["user_id"], world.riley_id);
    assert!(body["year"]["listened_ms"].as_u64().unwrap() < 120 * MINUTE);
    assert_eq!(body["now"].as_array().unwrap().len(), 1);
    assert_eq!(body["together"], json!([]));
    assert_eq!(titles(&body), ["First", "Second"], "Riley's own");
    for event in body["latest"].as_array().unwrap() {
        assert_eq!(event["user_id"], world.riley_id);
    }
    let body = read(&world, uri, Some(sam)).await;
    assert_eq!(body["state"], "hidden");
    assert_eq!(body["board"], json!([]));
    assert_eq!(body["patrons"], json!([]));
    // Their own page and the library's still answer them, without readers.
    assert!(read(&world, "/api/stats/me", Some(sam)).await["listened_ms"].as_u64() > Some(0));
    let shelves = read(&world, "/api/stats/library", Some(sam)).await;
    assert_eq!(shelves["readers"], Value::Null);
    set(
        &world,
        Method::PATCH,
        "/api/sharing/me",
        Some(sam),
        json!({"stats": true}),
    )
    .await;

    // The library's switch, which is not the one for places.
    let answer = set(
        &world,
        Method::PATCH,
        "/api/sharing/library",
        None,
        json!({"stats": false}),
    )
    .await;
    assert_eq!(
        answer.json(),
        json!({"places": true, "reviews": true, "stats": false})
    );
    let body = read(&world, uri, Some(riley)).await;
    assert_eq!(body["state"], "off");
    assert_eq!(body["board"], json!([]));
    let places = read(
        &world,
        &format!("/api/library/editions/{first}/patrons"),
        Some(riley),
    )
    .await;
    assert_eq!(places["enabled"], true);

    let operator = get(&world, uri, None).await;
    assert_eq!(operator.status, StatusCode::FORBIDDEN);
}

/// Stores a taste for `user` in `space` with one interest for each of
/// `interests`: the books they finished, and the direction they point in.
async fn store_taste(
    world: &World,
    user: i64,
    space: &bookclerk_library::VectorSpace,
    interests: &[(&[String], [f32; 3])],
) {
    use bookclerk_discover::{AxisDraft, Evidence, ProfileMember, SeedCoverage, SemanticProfile};
    let drafts = interests
        .iter()
        .map(|(works, direction)| AxisDraft {
            name: "An interest".into(),
            named_after: None,
            members: works
                .iter()
                .map(|work| {
                    let member = ProfileMember {
                        work_id: work.clone(),
                        weight: 1.0,
                        evidence: vec![Evidence::Finished],
                        also: Vec::new(),
                        built_with: None,
                    };
                    (member, direction.as_slice())
                })
                .collect(),
        })
        .collect();
    let wanted = interests.iter().map(|(works, _)| works.len()).sum();
    let seeds = SeedCoverage {
        wanted,
        with_vector: wanted,
    };
    let profile = SemanticProfile::assemble(space, drafts, Vec::new(), None, seeds);
    assert_eq!(profile.axes.len(), interests.len(), "each interest stands");
    world
        .store
        .put_discover_taste(
            &bookclerk_library::DiscoverSubject::User(user),
            "{}",
            Some(&profile.encode().unwrap()),
            bookclerk_library::SeedScope::Own,
        )
        .await
        .unwrap();
}

/// Patrons see whose taste is close to theirs and what those they may see
/// finished that fits it, under the sharing rules of their listening.
#[tokio::test]
async fn patrons_find_who_reads_alike_and_what_they_finished() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    let world = world().await;
    let (riley, sam) = (world.riley.as_str(), world.sam.as_str());
    let sam_id = sam_id(&world).await;
    let uri = "/api/stats/taste";
    let (ghosts, trains) = ([1.0, 0.0, 0.1], [0.0, 1.0, 0.1]);
    let mut editions = Vec::new();
    let mut works = Vec::new();
    for nth in 0..14 {
        // Twelve ghost stories, the last of them by another author, and two
        // books about trains.
        let author = if nth == 11 {
            "Hidden Hand"
        } else {
            "Ann Author"
        };
        let id = format!("B0TASTE{nth:03}");
        let edition = edition(&world, &id, &format!("Book {nth}"), author, None).await;
        works.push(work(&world, &edition).await);
        editions.push(edition);
    }
    // A model embedded the library; this node runs none.
    let space = bookclerk_library::VectorSpace {
        model: "@embedder/tiny".into(),
        revision: "r1".into(),
        packs: "en".into(),
    };
    let bytes = [ghosts, trains].map(|of| bookclerk_discover::vector_to_bytes(&of));
    let vectors: Vec<bookclerk_library::NewVector<'_>> = works
        .iter()
        .enumerate()
        .map(|(nth, id)| bookclerk_library::NewVector {
            target_id: id,
            vector: &bytes[usize::from(nth >= 12)],
            text_hash: "h",
        })
        .collect();
    world
        .store
        .put_vectors(bookclerk_library::VECTOR_KIND_WORK, &space, 3, &vectors)
        .await
        .unwrap();
    // Sam finished the ghost stories from the sixth on and a train book;
    // Riley has heard some of the seventh.
    for at in [6, 7, 8, 9, 10, 11, 12] {
        finish(&world, sam_id, &editions[at], Some(5.0)).await;
    }
    heard(&world, world.riley_id, &editions[7], ago(1, 12), 30).await;

    let body = read(&world, uri, Some(riley)).await;
    assert_eq!(body["state"], "on");
    assert_eq!(body["closest"], json!([]), "no taste yet");
    assert_eq!(body["fitting"], json!([]));

    store_taste(&world, world.riley_id, &space, &[(&works[..6], ghosts)]).await;
    let mut sams = works[6..11].to_vec();
    sams.push(works[0].clone());
    store_taste(&world, sam_id, &space, &[(&sams, ghosts)]).await;
    let body = read(&world, uri, Some(riley)).await;
    assert_eq!(body["closest"][0]["user_id"], sam_id, "{body}");
    assert_eq!(body["closest"][0]["alike"], 100);
    assert_eq!(body["patrons"].as_array().unwrap().len(), 1);
    let fitting = body["fitting"].as_array().unwrap();
    assert_eq!(fitting.len(), 4, "the best four: {body}");
    for book in fitting {
        assert_eq!(book["finished_by"], json!([sam_id]));
        assert_ne!(book["work_id"], works[7], "they started it");
        assert_ne!(book["work_id"], works[12], "about trains");
    }
    for work in body["works"].as_array().unwrap() {
        assert!(work["taste_match"].as_u64().unwrap() >= 60, "{work}");
    }
    assert!(!body.to_string().contains("rating"), "stars are private");

    // A book outside the patron's scope is not offered.
    for at in [6, 8] {
        finish(&world, world.riley_id, &editions[at], None).await;
    }
    let offered = |body: &Value| body["fitting"].to_string().contains(&works[11]);
    assert!(offered(&read(&world, uri, Some(riley)).await));
    hide_from_riley(&world, Some("Hidden Hand")).await;
    assert!(!offered(&read(&world, uri, Some(riley)).await));
    hide_from_riley(&world, None).await;

    // Hiding works both ways, and the library's switch for everyone.
    let hide = json!({"stats": false});
    let hidden = |body: &Value, state: &str| {
        assert_eq!(body["state"], state);
        for list in ["closest", "fitting", "patrons", "works"] {
            assert_eq!(body[list], json!([]), "{list}");
        }
    };
    set(
        &world,
        Method::PATCH,
        "/api/sharing/me",
        Some(sam),
        hide.clone(),
    )
    .await;
    hidden(&read(&world, uri, Some(riley)).await, "on");
    hidden(&read(&world, uri, Some(sam)).await, "hidden");
    set(&world, Method::PATCH, "/api/sharing/library", None, hide).await;
    hidden(&read(&world, uri, Some(riley)).await, "off");
    assert_eq!(get(&world, uri, None).await.status, StatusCode::FORBIDDEN);
}

/// The library's own stats count what the reader may see; the operator
/// reads them without the part about patrons.
#[tokio::test]
async fn the_library_counts_what_the_reader_may_see() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    let world = world().await;
    let riley = world.riley.as_str();
    let first = edition(&world, "B0STATS021", "First", "Ann Author", None).await;
    edition(&world, "B0STATS022", "Second", "Bob Writer", None).await;
    heard(&world, world.riley_id, &first, ago(1, 12), 60).await;
    finish(&world, world.riley_id, &first, Some(4.5)).await;
    let uri = "/api/stats/library";

    let operator = read(&world, uri, None).await;
    assert_eq!(operator["books"], 2);
    assert_eq!(operator["minutes"], 1200);
    assert_eq!(operator["authors"], 2);
    assert_eq!(operator["readers"], Value::Null);
    assert_eq!(operator["newest"].as_array().unwrap().len(), 2);

    let body = read(&world, uri, Some(riley)).await;
    assert_eq!(body["readers"]["played"], 1);
    assert_eq!(body["readers"]["waiting"].as_array().unwrap().len(), 1);
    assert_eq!(
        body["readers"]["loved"],
        json!([]),
        "one patron's stars are not told"
    );
    let mut others = vec![sam_id(&world).await];
    let kim = world
        .store
        .upsert_portal_identity("test", "kim-ext", Some("Kim"))
        .await
        .unwrap();
    others.push(kim.user_id.unwrap());
    for user in others {
        finish(&world, user, &first, Some(4.5)).await;
    }
    let body = read(&world, uri, Some(riley)).await;
    assert_eq!(body["readers"]["loved"][0]["rating"], 4.5);
    assert_eq!(body["readers"]["loved"][0]["ratings"], 3);
    assert_eq!(body["sources"][0]["works"], 2);

    hide_from_riley(&world, Some("Bob Writer")).await;
    let body = read(&world, uri, Some(riley)).await;
    assert_eq!(body["books"], 1);
    assert_eq!(body["minutes"], 600);
    assert_eq!(body["readers"]["waiting"], json!([]));
    assert!(!body.to_string().contains("Bob Writer"));
    let bad = get(&world, "/api/stats/library?tz=nowhere", Some(riley)).await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST);
}

/// A patron sets their own goal, zone and answer to the note, a field at a
/// time; only who may set patron limits sets the library's shared goal.
#[tokio::test]
async fn goals_are_set_by_who_they_belong_to() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    let world = world().await;
    let riley = Some(world.riley.as_str());
    let settings = "/api/stats/settings";
    let patch = |body: Value| set(&world, Method::PATCH, settings, riley, body);

    let answer = patch(json!({"notice_seen": true})).await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.json());
    let answer = patch(json!({"goal": {"kind": "books", "target": 24}})).await;
    assert_eq!(answer.json()["notice_seen"], true, "left as it was");
    assert_eq!(
        answer.json()["goal"],
        json!({"kind": "books", "target": 24})
    );
    let answer = patch(json!({"goal": null})).await;
    assert_eq!(answer.json()["goal"], Value::Null);
    for (body, status) in [
        (json!({"goal": {"kind": "books", "target": 0}}), 400),
        (json!({"goal": {"kind": "pages", "target": 5}}), 422),
        (json!({"time_zone": "Mars/Olympus"}), 400),
        (json!({"zone": "UTC"}), 422),
    ] {
        assert_eq!(patch(body.clone()).await.status.as_u16(), status, "{body}");
    }
    let operator = set(
        &world,
        Method::PATCH,
        settings,
        None,
        json!({"notice_seen": true}),
    )
    .await;
    assert_eq!(operator.status, StatusCode::FORBIDDEN);
    let body = read(&world, "/api/stats/patrons", riley).await;
    assert_eq!(body["notice"], false);
    assert_eq!(body["year"]["goal_hours"], Value::Null);

    let goal = "/api/stats/goal";
    let put = |cookie, body: Value| set(&world, Method::PUT, goal, cookie, body);
    let answer = put(riley, json!({"hours": 500})).await;
    assert_eq!(answer.status, StatusCode::FORBIDDEN);
    let answer = put(None, json!({"hours": 500})).await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.json());
    assert_eq!(answer.json(), json!({"hours": 500}));
    let body = read(&world, "/api/stats/patrons", riley).await;
    assert_eq!(body["year"]["goal_hours"], 500);
    assert_eq!(body["year"]["may_set_goal"], false, "a Member");
    assert_eq!(
        put(None, json!({"hours": 0})).await.status,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        put(None, json!({})).await.status,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    put(None, json!({"hours": null})).await;
    let body = read(&world, "/api/stats/patrons", riley).await;
    assert_eq!(body["year"]["goal_hours"], Value::Null);

    // An Administrator is offered the goal only while an Owner lets them
    // set what applies to every patron.
    world
        .store
        .set_user_role(world.riley_id, UserRole::Administrator)
        .await
        .unwrap();
    let body = read(&world, "/api/stats/patrons", riley).await;
    assert_eq!(body["year"]["may_set_goal"], true);
    let switches = format!("/api/users/{}/admin-controls", world.riley_id);
    let answer = set(
        &world,
        Method::PATCH,
        &switches,
        None,
        json!({"changes": {"set_patron_limits": "off"}}),
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.json());
    let body = read(&world, "/api/stats/patrons", riley).await;
    assert_eq!(body["year"]["may_set_goal"], false);
    assert_eq!(
        put(riley, json!({"hours": 5})).await.status,
        StatusCode::FORBIDDEN
    );
}

/// A written review shows among the latest listens while both sharing
/// switches of its writer and the library allow it, never what it says.
#[tokio::test]
async fn a_review_shows_only_while_reviews_are_shared() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    let world = world().await;
    let (riley, sam) = (world.riley.as_str(), world.sam.as_str());
    let sam_id = sam_id(&world).await;
    let first = edition(&world, "B0STATS041", "First", "Ann Author", None).await;
    let written = work(&world, &first).await;
    let review = Review {
        title: None,
        text: "Kept me awake.".into(),
    };
    world
        .store
        .write_user_review(sam_id, &written, Some(&review), None)
        .await
        .unwrap();
    let uri = "/api/stats/patrons";
    let reviewed = |body: &Value| body["latest"].as_array().unwrap().len();

    let body = read(&world, uri, Some(riley)).await;
    let latest = body["latest"].as_array().unwrap();
    assert_eq!(latest.len(), 1, "{body}");
    assert_eq!(latest[0]["kind"], "reviewed");
    assert_eq!(latest[0]["user_id"], sam_id);
    assert_eq!(latest[0]["work_id"], written);
    assert_eq!(titles(&body), ["First"]);
    assert!(
        !body.to_string().contains("awake"),
        "only that there is one"
    );

    // Sam hides their reviews, then the library stops sharing any.
    for (who, target) in [
        (Some(sam), "/api/sharing/me"),
        (None, "/api/sharing/library"),
    ] {
        for shown in [false, true] {
            let answer = set(
                &world,
                Method::PATCH,
                target,
                who,
                json!({"reviews": shown}),
            )
            .await;
            assert_eq!(answer.status, StatusCode::OK, "{}", answer.json());
            let body = read(&world, uri, Some(riley)).await;
            assert_eq!(reviewed(&body), usize::from(shown), "{target}: {body}");
            assert_eq!(body["patrons"].as_array().unwrap().len(), 2);
        }
    }

    hide_from_riley(&world, Some("Ann Author")).await;
    let body = read(&world, uri, Some(riley)).await;
    assert_eq!(reviewed(&body), 0, "outside their scope: {body}");
}
