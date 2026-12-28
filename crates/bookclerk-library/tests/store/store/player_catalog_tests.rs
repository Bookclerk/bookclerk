//! The player API's catalog reads, under every database profile.

use super::*;
use crate::config_documents::default_work_scope;
use crate::models::UserRole;
use crate::store::library_index::{WorkFilter, WorkSort};
use crate::store::NewBook;
use crate::test_support::{sqlite::memory, Profile};
use crate::NewPlaybackSession;
use crate::PlayerKind;
use crate::WorkFormat;

/// Scans `asin` onto `acct` with `author` and `narrator`, acquires it when
/// `acquired`, and answers its work and edition.
async fn title(
    store: &LibraryStore,
    asin: &str,
    name: &str,
    author: &str,
    acquired: bool,
) -> (String, String) {
    let mut book = NewBook::minimal(asin, "acct", "us", name);
    book.authors = Some(author.into());
    book.narrators = Some("Nia Narrator".into());
    let saved = store.upsert_book(&book).await.unwrap();
    if acquired {
        store
            .set_acquire_status(
                &saved.holding_id,
                "acct",
                AcquireStatus::Acquired,
                Some("k.m4b"),
                None,
            )
            .await
            .unwrap();
    }
    let work = store
        .work_of_holding(&saved.holding_id)
        .await
        .unwrap()
        .unwrap();
    store
        .refresh_library_works(std::slice::from_ref(&work))
        .await
        .unwrap();
    let edition = store
        .edition_of_holding(&saved.holding_id)
        .await
        .unwrap()
        .unwrap();
    (work, edition)
}

/// A store under `profile` with one store account.
async fn store_under(profile: Profile) -> LibraryStore {
    let store = memory(profile).await.into_store();
    store
        .upsert_account("audible", "acct", "us", None, true, "audible")
        .await
        .unwrap();
    store
}

#[tokio::test]
async fn items_are_acquired_audio_editions_with_index_values() {
    for profile in Profile::ALL {
        let store = store_under(profile).await;
        let (work, edition) = title(&store, "B001", "The Hobbit", "J. R. R. Tolkien", true).await;
        let (other_work, other) = title(&store, "B002", "Unread", "Someone Else", false).await;
        let picked = store
            .player_editions_of_works(&[work.clone(), other_work.clone()])
            .await
            .unwrap();
        assert_eq!(picked.get(&work), Some(&edition), "{}", profile.name());
        assert!(!picked.contains_key(&other_work));

        let items = store
            .player_items(&[other.clone(), edition.clone(), "nope".into()])
            .await
            .unwrap();
        assert_eq!(items.len(), 1);
        let item = &items[0];
        assert_eq!(item.edition_id, edition);
        assert_eq!(item.work_id, work);
        assert_eq!(item.title, "The Hobbit");
        assert_eq!(item.authors.len(), 1);
        assert_eq!(item.authors[0].key, "j. r. r. tolkien");
        assert_eq!(item.authors[0].value, "J. R. R. Tolkien");
        assert_eq!(item.narrators[0].value, "Nia Narrator");
        assert!(!item.abridged);
    }
}

#[tokio::test]
async fn pages_are_read_by_position_with_a_total() {
    for profile in Profile::ALL {
        let store = store_under(profile).await;
        for (asin, name) in [("B1", "Alpha"), ("B2", "Beta"), ("B3", "Gamma")] {
            title(&store, asin, name, "Ann Author", true).await;
        }
        title(&store, "B4", "Delta", "Ann Author", false).await;
        let query = WorkPageQuery {
            sort: WorkSort::Title,
            status: Some(AcquireStatus::Acquired),
            ..WorkPageQuery::default()
        };
        let (first, total) = store.player_items_page(&query, 0, 2, false).await.unwrap();
        assert_eq!(total, 3, "{}", profile.name());
        let names: Vec<&str> = first.iter().map(|i| i.title.as_str()).collect();
        assert_eq!(names, ["Alpha", "Beta"]);
        let (rest, _) = store.player_items_page(&query, 2, 2, false).await.unwrap();
        assert_eq!(rest.len(), 1);
        assert_eq!(rest[0].title, "Gamma");
        let (reversed, _) = store.player_items_page(&query, 0, 1, true).await.unwrap();
        assert_eq!(reversed[0].title, "Gamma");
        let (past, total) = store.player_items_page(&query, 9, 2, false).await.unwrap();
        assert!(past.is_empty());
        assert_eq!(total, 3);

        // A filter on an index value and the library's default scope.
        let scope = default_work_scope(&store).await.unwrap();
        let filtered = WorkPageQuery {
            filter: Some(WorkFilter::Facet {
                facet: WorkFacet::Author,
                value: "ann author".into(),
            }),
            scope,
            ..query.clone()
        };
        let (_, total) = store
            .player_items_page(&filtered, 0, 10, false)
            .await
            .unwrap();
        assert_eq!(total, 3);
    }
}

#[tokio::test]
async fn sessions_list_newest_first_with_a_total() {
    for profile in Profile::ALL {
        let store = store_under(profile).await;
        let (_, edition) = title(&store, "B9", "Sessions", "Ann Author", true).await;
        let user = store
            .create_user(UserRole::Member, Some("Riley"), None)
            .await
            .unwrap()
            .id;
        let mut opened = Vec::new();
        for _ in 0..3 {
            let session = store
                .open_playback_session(NewPlaybackSession {
                    user_id: user,
                    edition_id: &edition,
                    serving_node_id: "node-1",
                    played: crate::PlayedCopy {
                        destination: "local",
                        key: None,
                    },
                    files_digest: "digest",
                    client_kind: PlayerKind::App,
                    client_name: "Lissen",
                    language: None,
                    default_language: None,
                    start: None,
                })
                .await
                .unwrap();
            opened.push(session.id);
        }
        let (page, total) = store.list_playback_sessions(user, 0, 2).await.unwrap();
        assert_eq!(total, 3, "{}", profile.name());
        assert_eq!(page.len(), 2);
        let (rest, _) = store.list_playback_sessions(user, 2, 2).await.unwrap();
        assert_eq!(rest.len(), 1);
        let mut seen: Vec<String> = page.into_iter().chain(rest).map(|s| s.id).collect();
        seen.sort();
        opened.sort();
        assert_eq!(seen, opened);
        let (none, total) = store.list_playback_sessions(user + 1, 0, 2).await.unwrap();
        assert!(none.is_empty());
        assert_eq!(total, 0);
    }
}

/// Stamps the exact query sent by the canonical (SQLite-shaped) SeaORM proxy.
fn player_query_envelope(
    statement: sea_orm::Statement,
) -> bookclerk_db_exec::AdapterExecuteRequest {
    use bookclerk_plugin_abi::{
        DbPlanStatementKind, DbResultSelection, ExecuteRequest, TypedDbStatement,
    };

    let sql = crate::unquote_sea_identifiers(&statement.sql);
    bookclerk_plugin_abi::validate_sql_v1_grammar(&sql, false)
        .unwrap_or_else(|err| panic!("{sql}: {err}"));
    let bind = statement
        .values
        .into_iter()
        .flat_map(|v| v.0)
        .map(|v| bookclerk_db_exec::db_value_from_sea(&v).unwrap())
        .collect();
    let req = ExecuteRequest {
        operation_id: "player-catalog-read".into(),
        statements: vec![TypedDbStatement {
            sql: sql.clone(),
            parameters: bind,
            kind: DbPlanStatementKind::Select,
            max_rows: 0,
            result_selection: DbResultSelection::Rows,
            parameter_sets: Vec::new(),
        }],
        request_hash: String::new(),
        deadline_unix_ms: 0,
    };
    bookclerk_db_exec::stamp_adapter_execute(req, &crate::migrations::host_sql_type_env())
        .unwrap_or_else(|err| panic!("{sql}: {err}"))
}

#[test]
fn player_queries_pass_canonical_grammar_and_the_proxy_type_checker() {
    use sea_orm::DbBackend;
    let filters = WorkPageQuery {
        format: Some(WorkFormat::Audiobook),
        status: Some(AcquireStatus::Acquired),
        ..WorkPageQuery::default()
    };
    let queries = [
        matching_facet_query(&filters, WorkFacet::Author, "%_")
            .limit(4)
            .build(DbBackend::Sqlite),
        matching_facet_query(&filters, WorkFacet::Author, "")
            .limit(4)
            .build(DbBackend::Sqlite),
        player_runtime_query(&filters).build(DbBackend::Sqlite),
    ];
    for statement in queries {
        player_query_envelope(statement);
    }
}

#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL"]
async fn postgres_player_runtime_keeps_the_full_int64_wire_result() {
    use bookclerk_db_exec::{execute_typed_envelope_on_connection, AtomicSession, ExecCaps};
    use bookclerk_plugin_abi::{DbCapabilities, DbValue};
    use sea_orm::{ConnectOptions, ConnectionTrait, Database, DbBackend};

    let Ok(url) = std::env::var("BOOKCLERK_TEST_POSTGRES_URL") else {
        assert_ne!(
            std::env::var("BOOKCLERK_REQUIRE_POSTGRES_TESTS").as_deref(),
            Ok("1")
        );
        return;
    };
    let mut options = ConnectOptions::new(url);
    options.max_connections(1);
    let db = Database::connect(options).await.unwrap();
    // Temporary tables live only in this test's dedicated connection.
    for sql in [
        "CREATE TEMP TABLE library_work_rows(work_id TEXT PRIMARY KEY, holding_count BIGINT)",
        "CREATE TEMP TABLE expressions(id TEXT PRIMARY KEY, work_id TEXT)",
        "CREATE TEMP TABLE editions(id TEXT PRIMARY KEY, expression_id TEXT, media_kind TEXT, duration_minutes BIGINT)",
        "CREATE TEMP TABLE edition_acquisitions(edition_id TEXT PRIMARY KEY, status TEXT, updated_at TEXT)",
        "INSERT INTO library_work_rows VALUES ('one',1),('two',1)",
        "INSERT INTO expressions VALUES ('x1','one'),('x2','two')",
        "INSERT INTO editions VALUES ('e1','x1','audio',2000000000),('e2','x2','audio',2000000000)",
        "INSERT INTO edition_acquisitions VALUES ('e1','acquired','today'),('e2','acquired','today')",
    ] {
        db.execute_unprepared(sql).await.unwrap();
    }
    let query = player_runtime_query(&WorkPageQuery::default()).build(DbBackend::Sqlite);
    let envelope = player_query_envelope(query);
    let reply = execute_typed_envelope_on_connection(
        &db,
        &envelope,
        ExecCaps::from_capabilities(&DbCapabilities::advertised_postgres()),
        AtomicSession::default(),
    )
    .await
    .unwrap();
    assert_eq!(
        reply.statements[0].rows[0].values,
        [DbValue::Int64(2), DbValue::Int64(4_000_000_000)]
    );
}

#[tokio::test]
async fn player_facet_wildcards_are_literal_under_each_profile() {
    for profile in Profile::ALL {
        let store = store_under(profile).await;
        let name = r"Percent% Under_score Back\slash";
        title(&store, "B001", "One", name, true).await;
        title(&store, "B002", "Two", "Plain Name", true).await;
        let query = WorkPageQuery::default();
        for text in ["%", "_", r"\", " UnDeR_ "] {
            let hits = store
                .player_matching_facets(&query, WorkFacet::Author, text, 4)
                .await
                .unwrap();
            assert_eq!(
                hits.iter().map(|h| h.value.as_str()).collect::<Vec<_>>(),
                [name],
                "{}: {text}",
                profile.name()
            );
        }
        assert_eq!(
            store
                .player_matching_facets(&query, WorkFacet::Author, " ", 4)
                .await
                .unwrap()
                .len(),
            2
        );
    }
}

#[tokio::test]
async fn player_facets_match_late_keys_literally_and_totals_follow_scope() {
    use crate::WorkScope;
    use sea_orm::ConnectionTrait as _;
    for profile in Profile::ALL {
        let store = store_under(profile).await;
        let (visible, edition) = title(&store, "B1", "First", "ZZ Scope%", true).await;
        title(&store, "B2", "Second", "ZZ Hidden%", true).await;
        store
            .db()
            .execute_unprepared(&format!(
                "UPDATE editions SET duration_minutes = 25 WHERE id = '{edition}'"
            ))
            .await
            .unwrap();
        store
            .db()
            .execute_unprepared(&format!(
            "WITH RECURSIVE names(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM names WHERE n<5250) \
         INSERT INTO library_work_facets (work_id,facet,key,value) \
         SELECT '{visible}','author',printf('early%05d',n),printf('Early%05d',n) FROM names"
        ))
            .await
            .unwrap();
        let filters = WorkPageQuery {
            scope: Some(WorkScope {
                exclude: vec![(WorkFacet::Author, "zz hidden%".into())],
                ..WorkScope::default()
            }),
            format: Some(WorkFormat::Audiobook),
            status: Some(AcquireStatus::Acquired),
            ..WorkPageQuery::default()
        };
        let hits = store
            .player_matching_facets(&filters, WorkFacet::Author, "%", 1)
            .await
            .unwrap();
        assert_eq!(
            hits.iter().map(|hit| hit.key.as_str()).collect::<Vec<_>>(),
            ["zz scope%"]
        );
        // Even a one-row adapter returns all requested matching groups, in key order.
        let page = store
            .player_matching_facets(&filters, WorkFacet::Author, "early", 3)
            .await
            .unwrap();
        assert_eq!(
            page.iter()
                .map(|group| group.key.as_str())
                .collect::<Vec<_>>(),
            ["early00001", "early00002", "early00003"],
            "{}",
            profile.name()
        );
        let totals = store.player_catalog_totals(&filters).await.unwrap();
        assert_eq!(totals.items, 1);
        assert_eq!(totals.minutes, 25);
        assert_eq!(totals.authors, 5251);
    }
}

#[tokio::test]
async fn player_runtime_includes_works_past_the_former_stats_cap() {
    use sea_orm::ConnectionTrait as _;
    for profile in Profile::ALL {
        let store = store_under(profile).await;
        for seed in [
        "WITH RECURSIVE ids(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM ids WHERE n<20001) \
         INSERT INTO works(id,kind,title,created_at,updated_at) \
         SELECT printf('w%05d',n),'book','Title','','' FROM ids",
        "INSERT INTO expressions(id,work_id,kind,abridgement,created_at,updated_at) \
         SELECT id,id,'narration','unknown','','' FROM works",
        "INSERT INTO editions(id,expression_id,media_kind,title,duration_minutes,created_at,updated_at) \
         SELECT id,id,'audio','Title',200000,'','' FROM expressions",
        "INSERT INTO edition_acquisitions(edition_id,status,holding_id,updated_at) \
         SELECT id,'acquired',id,'' FROM editions",
        "INSERT INTO library_work_rows(work_id,kind,title,sort_title,sort_author,formats,held_formats,acquire_status, \
         edition_count,holding_count,added_at,sort_series,length_minutes,purchased_at,refreshed_at) \
         SELECT id,kind,title,title,'','audiobook','audiobook:acquired:0','acquired',1,1,'','',2,'','' FROM works",
    ] {
        store.db().execute_unprepared(seed).await.unwrap();
    }
        let totals = store
            .player_catalog_totals(&WorkPageQuery::default())
            .await
            .unwrap();
        assert_eq!(totals.items, 20_001);
        assert_eq!(totals.minutes, 4_000_200_000);
    }
}
