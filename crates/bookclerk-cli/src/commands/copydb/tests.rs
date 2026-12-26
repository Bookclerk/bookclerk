//! Tests for `bookclerk export postgres`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use super::{load_flat_books, split_title_subtitle};
use bookclerk_library::{AcquireStatus, LibraryStore, NewBook};
use sqlx::{AssertSqlSafe, Connection as _};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};

/// A file's first line is the URL; the certificate it names is read into
/// it, and a problem is reported without the password.
#[test]
fn the_url_comes_from_a_file_and_errors_never_repeat_it() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("url");
    let read = |text: &str| {
        std::fs::write(&file, text).unwrap();
        super::read_url(Some(&file)).map(|url| url.to_string())
    };
    assert_eq!(
        read(" postgres://u:hunter2-a@db/lib \nnotes\n").unwrap(),
        "postgres://u:hunter2-a@db/lib"
    );
    assert!(read("postgres://u:hunter2-a@db?dbname=lib").is_ok());
    let missing = dir.path().join("ca.pem");
    for text in [
        String::new(),
        "postgres://u:hunter2-d@db".into(),
        "postgres://u:hunter2-d@db/?dbname=".into(),
        format!(
            "postgres://u:hunter2-b@db/lib?sslrootcert={}",
            missing.display()
        ),
    ] {
        let err = format!("{:#}", read(&text).unwrap_err());
        assert!(!err.contains("hunter2"), "{err}");
    }
}

/// A URL the TLS rule cannot judge is refused before anything is dialled.
#[tokio::test]
async fn an_export_with_an_unread_certificate_path_is_refused() {
    let err = super::connect("postgres://u:hunter2@db.example.com/lib?sslrootcert=ca.pem")
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("names a file that was not read"), "{err}");
    assert!(!err.contains("hunter2"), "{err}");
}

/// A PostgreSQL server that accepts every sign-in and statement, stores
/// nothing, and records the statements in order.
async fn recording_server() -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen: Arc<Mutex<Vec<String>>> = Arc::default();
    let log = Arc::clone(&seen);
    bookclerk_config::task::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let _ = serve(stream, &log).await;
        }
    });
    (format!("postgres://u:pw@127.0.0.1:{port}/lib"), seen)
}

/// Appends one backend message to `out`.
fn reply(out: &mut Vec<u8>, kind: u8, body: &[u8]) {
    out.push(kind);
    out.extend(u32::try_from(body.len() + 4).unwrap().to_be_bytes());
    out.extend(body);
}

/// Answers one connection until it closes.
async fn serve(mut stream: TcpStream, log: &Mutex<Vec<String>>) -> std::io::Result<()> {
    let length = stream.read_u32().await?;
    let mut startup = vec![0; length as usize - 4];
    stream.read_exact(&mut startup).await?;
    assert_eq!(startup[..4], 196_608u32.to_be_bytes(), "a startup message");
    let mut out = Vec::new();
    reply(&mut out, b'R', &0u32.to_be_bytes());
    reply(&mut out, b'Z', b"I");
    stream.write_all(&out).await?;

    // Prepared statements by name: the SQL and its parameter types.
    let mut prepared: HashMap<String, (String, Vec<u8>)> = HashMap::new();
    let mut running = String::new();
    let mut status = b'I';
    loop {
        let kind = stream.read_u8().await?;
        let length = stream.read_u32().await?;
        let mut body = vec![0; length as usize - 4];
        stream.read_exact(&mut body).await?;
        let mut texts = body
            .split(|byte| *byte == 0)
            .map(|text| String::from_utf8_lossy(text).into_owned());
        let mut out = Vec::new();
        match kind {
            b'Q' => {
                let sql = texts.next().unwrap();
                match sql.split_whitespace().next() {
                    Some("BEGIN") => status = b'T',
                    Some("COMMIT" | "ROLLBACK") => status = b'I',
                    _ => {}
                }
                log.lock().unwrap().push(sql);
                reply(&mut out, b'C', b"OK\0");
                reply(&mut out, b'Z', &[status]);
            }
            b'P' => {
                let (name, sql) = (texts.next().unwrap(), texts.next().unwrap());
                let types = body[name.len() + sql.len() + 2..].to_vec();
                prepared.insert(name, (sql, types));
                reply(&mut out, b'1', &[]);
            }
            b'D' => {
                let name = String::from_utf8_lossy(&body[1..body.len() - 1]).into_owned();
                reply(&mut out, b't', &prepared[&name].1);
                reply(&mut out, b'n', &[]);
            }
            b'B' => {
                let name = texts.nth(1).unwrap();
                running = prepared[&name].0.clone();
                reply(&mut out, b'2', &[]);
            }
            b'E' => {
                log.lock().unwrap().push(running.clone());
                reply(&mut out, b'C', b"OK 1\0");
            }
            b'C' => reply(&mut out, b'3', &[]),
            b'S' => reply(&mut out, b'Z', &[status]),
            b'X' => return Ok(()),
            _ => {}
        }
        stream.write_all(&out).await?;
    }
}

/// A library with one title that fills every part of both layouts, and one
/// that shares its author and series.
async fn small_library() -> LibraryStore {
    let store = LibraryStore::from_connection(
        bookclerk_plugin_database_sqlite::open_memory()
            .await
            .expect("sqlite memory"),
    );
    store
        .upsert_account("audible", "a-acct", "us", Some("Mine"), true, "audible")
        .await
        .unwrap();
    store
        .upsert_saved_filter("Long", "length:>600")
        .await
        .unwrap();
    for (asin, title) in [("B0DUNE", "Dune: Deluxe"), ("B0MESSIAH", "Dune Messiah")] {
        let mut book = NewBook::minimal(asin, "a-acct", "us", title);
        book.authors = Some("Frank Herbert".into());
        book.series = Some("Dune".into());
        book.length_minutes = Some(1260);
        book.purchased_at = Some(chrono::Utc::now());
        store.upsert_book(&book).await.unwrap();
    }
    store
}

/// Each layout replaces its rows inside one transaction, and writes an
/// author and a series that two titles share only once.
#[tokio::test]
async fn each_layout_replaces_its_rows_in_one_transaction() {
    let store = small_library().await;
    let source = std::path::Path::new("library.db");
    for classic in [true, false] {
        let (url, seen) = recording_server().await;
        let mut client = super::connect(&url).await.unwrap();
        let books = load_flat_books(&store).await.unwrap();
        let tables: &[(&str, usize)] = if classic {
            super::export_classic(books, &mut client, source)
                .await
                .unwrap();
            &[
                ("\"Books\"", 2),
                ("\"LibraryBooks\"", 2),
                ("\"UserDefinedItem\"", 2),
                // The empty one every classic library has, and the author.
                ("\"Contributors\"", 2),
                ("\"BookContributor\"", 2),
                ("\"Series\"", 1),
                ("\"SeriesBook\"", 2),
            ]
        } else {
            super::export_flat(&store, books, &mut client, source)
                .await
                .unwrap();
            &[("accounts", 1), ("books", 2), ("saved_filters", 1)]
        };
        client.close().await.unwrap();

        let seen = seen.lock().unwrap();
        let at = |text: &str| seen.iter().position(|sql| sql == text).expect("statement");
        let (begin, commit) = (at("BEGIN"), at("COMMIT"));
        for (table, rows) in tables {
            let wiped = at(&format!("DELETE FROM {table}"));
            let written: Vec<usize> = seen
                .iter()
                .enumerate()
                .filter(|(_, sql)| sql.starts_with(&format!("INSERT INTO {table} (")))
                .map(|(index, _)| index)
                .collect();
            assert_eq!(written.len(), *rows, "{table}");
            assert!(begin < wiped && wiped < written[0], "{table}");
            assert!(written.iter().all(|index| *index < commit), "{table}");
        }
    }
}

/// The server's own error is reported, without the URL's password.
#[tokio::test]
async fn a_server_that_is_not_there_is_reported_without_the_password() {
    let port = TcpListener::bind("127.0.0.1:0")
        .await
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    for query in ["", "?sslmode=require", "?statement-cache-capacity=many"] {
        let url = format!("postgres://u:hunter2-c@127.0.0.1:{port}/lib{query}");
        let err = format!("{:#}", super::connect(&url).await.unwrap_err());
        assert!(!err.contains("hunter2"), "{err}");
    }
}

/// Both layouts write every row, twice over, into a real server.
#[tokio::test]
#[ignore = "requires BOOKCLERK_TEST_POSTGRES_URL and a disposable Postgres"]
async fn postgres_export_writes_both_layouts_and_replaces_them_on_a_second_run() {
    let url = std::env::var("BOOKCLERK_TEST_POSTGRES_URL").expect("test server URL");
    let mut admin = super::connect(&url).await.unwrap();
    let name = format!(
        "bc_export_{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    );
    sqlx::query(AssertSqlSafe(format!("CREATE DATABASE {name}")))
        .execute(&mut admin)
        .await
        .unwrap();
    let mut unit = url::Url::parse(&url).unwrap();
    unit.set_path(&name);
    let mut client = super::connect(unit.as_str()).await.unwrap();

    let store = small_library().await;

    let source = std::path::Path::new("library.db");
    for _ in 0..2 {
        let books = load_flat_books(&store).await.unwrap();
        super::export_classic(books, &mut client, source)
            .await
            .unwrap();
    }
    let count = |sql: &'static str| sqlx::query_scalar::<_, i64>(sql);
    assert_eq!(
        count(
            r#"SELECT count(*) FROM "Books" b JOIN "LibraryBooks" USING ("BookId")
               JOIN "UserDefinedItem" USING ("BookId") JOIN "SeriesBook" USING ("BookId")
               JOIN "BookContributor" USING ("BookId")
               WHERE b."Title" = 'Dune' AND b."Subtitle" = 'Deluxe'
                 AND b."LengthInMinutes" = 1260"#
        )
        .fetch_one(&mut client)
        .await
        .unwrap(),
        1
    );
    // The two layouts share table names only up to letter case.
    for _ in 0..2 {
        let books = load_flat_books(&store).await.unwrap();
        super::export_flat(&store, books, &mut client, source)
            .await
            .unwrap();
    }
    assert_eq!(
        count(
            "SELECT count(*) FROM books b JOIN accounts a USING (account_id), saved_filters f
             WHERE b.title = 'Dune: Deluxe' AND b.length_minutes = 1260 AND b.purchased_at IS NOT NULL
               AND a.label = 'Mine' AND f.query = 'length:>600'"
        )
        .fetch_one(&mut client)
        .await
        .unwrap(),
        1
    );
    client.close().await.unwrap();
    sqlx::query(AssertSqlSafe(format!("DROP DATABASE {name}")))
        .execute(&mut admin)
        .await
        .unwrap();
}

/// The export reads every account title from the library model, with
/// its acquire state, and numbers the rows from 1.
#[tokio::test]
async fn the_export_reads_each_account_title_from_the_library() {
    let store = LibraryStore::from_connection(
        bookclerk_plugin_database_sqlite::open_memory()
            .await
            .expect("sqlite memory"),
    );
    assert!(load_flat_books(&store).await.unwrap().is_empty());
    for account in ["a-acct", "b-acct"] {
        store
            .upsert_account("audible", account, "us", None, true, "audible")
            .await
            .unwrap();
    }
    let mut dune = NewBook::minimal("B0DUNE", "a-acct", "us", "Dune: Deluxe");
    dune.authors = Some("Frank Herbert".into());
    dune.series = Some("Dune".into());
    dune.series_index = Some("1".into());
    dune.length_minutes = Some(1260);
    let held = store.upsert_book(&dune).await.unwrap();
    store
        .upsert_book(&NewBook::minimal("B0EMMA", "b-acct", "us", "Emma"))
        .await
        .unwrap();
    store
        .set_holding_acquire_status(
            &held.holding_id,
            AcquireStatus::Acquired,
            Some("Frank Herbert/Dune.m4b"),
            None,
        )
        .await
        .unwrap();

    let books = load_flat_books(&store).await.unwrap();
    assert_eq!(books.len(), 2);
    let mut ids: Vec<i64> = books.iter().map(|b| b.id).collect();
    ids.sort_unstable();
    assert_eq!(ids, [1, 2]);
    let dune = books.iter().find(|b| b.product_id == "B0DUNE").unwrap();
    assert_eq!(dune.uuid, held.holding_id);
    assert_eq!(dune.account_id, "a-acct");
    assert_eq!(dune.asin.as_deref(), Some("B0DUNE"));
    assert_eq!(dune.authors.as_deref(), Some("Frank Herbert"));
    assert_eq!(dune.series.as_deref(), Some("Dune"));
    assert_eq!(dune.length_minutes, Some(1260));
    assert_eq!(dune.acquire_status, AcquireStatus::Acquired.as_str());
    assert_eq!(dune.storage_key.as_deref(), Some("Frank Herbert/Dune.m4b"));
    assert_eq!(dune.pdf_status, AcquireStatus::NotAcquired.as_str());
    assert_eq!(dune.tags, None);
    assert!(!dune.is_finished);
    assert_eq!(
        split_title_subtitle(&dune.title, dune.subtitle.as_deref()),
        ("Dune".to_string(), "Deluxe".to_string())
    );
    let emma = books.iter().find(|b| b.product_id == "B0EMMA").unwrap();
    assert_eq!(emma.acquire_status, AcquireStatus::NotAcquired.as_str());
    assert_eq!(emma.storage_key, None);
}
