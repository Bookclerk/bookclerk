//! `bookclerk export postgres` (hidden alias: `copydb`) — SQLite → PostgreSQL.
//!
//! `--format flat` writes Bookclerk's flat layout (`accounts`, and one `books`
//! row per account title read from the library model).
//! `--format classic` writes the Libation EF schema (`Books`, `LibraryBooks`, …).

//!
//! The connection URL carries the password, so it comes from a file or from
//! stdin and never from the command line. The connection follows the same
//! rule as the library's own database
//! ([`bookclerk_db_exec::pg_transport`]): TLS, except to loopback.

use std::collections::HashMap;
use std::path::PathBuf;

use anyhow::Context as _;
use bookclerk_config::Config;
use bookclerk_db_exec::pg_transport::{PgTls, PgTransport};
use bookclerk_library::{content_kind_to_classic, AcquireStatus};
use clap::{Args, ValueEnum};
use sqlx::{AssertSqlSafe, Connection as _, PgConnection};
use zeroize::Zeroizing;

/// Runs one statement on a transaction: the SQL, then its parameters.
macro_rules! execute {
    ($tx:expr, $sql:expr $(, $param:expr)* $(,)?) => {
        sqlx::query($sql)$(.bind($param))*.execute(&mut **$tx)
    };
}

#[derive(Debug, Clone, Copy, ValueEnum, Default)]
/// Destination schema for `bookclerk export postgres` (classic Libation vs Bookclerk flat).
pub enum CopyDbFormat {
    /// Classic Libation EF / Postgres schema.
    Classic,
    /// Bookclerk flat layout: one `books` row per account title.
    #[default]
    Flat,
}

#[derive(Debug, Args)]
/// CLI flags for copying `library.db` into PostgreSQL.
pub struct CopyDbArgs {
    /// File holding the PostgreSQL connection URL (`postgres://user:password@host/db`). Without it the URL is read from stdin, or asked for on a terminal.
    #[arg(long, value_name = "PATH")]
    url_file: Option<PathBuf>,
    /// Source SQLite path (default: `{files_dir}/library.db`).
    #[arg(long)]
    source: Option<PathBuf>,
    /// Output schema format.
    #[arg(long, value_enum, default_value_t = CopyDbFormat::Classic)]
    format: CopyDbFormat,
}

/// Opens the source SQLite read-only and writes the chosen schema to PostgreSQL.
pub async fn run(args: CopyDbArgs, config: &Config) -> anyhow::Result<()> {
    // Before the library is opened: a missing URL fails at once.
    let url = read_url(args.url_file.as_deref())?;
    let paths = config.paths();
    let source = args
        .source
        .clone()
        .unwrap_or_else(|| paths.library_db.clone());
    let mut cfg = config.clone();
    if let Some(src) = &args.source {
        cfg.database.sqlite.path = Some(src.clone());
    }
    // Apply host schema through the staged sqlite adapter (no in-process
    // implementation-crate linkage).
    let store = bookclerk_plugin_host::open_library_store_for_plugin(&cfg, "sqlite").await?;
    let books = load_flat_books(&store).await?;
    let mut client = connect(&url).await?;
    match args.format {
        CopyDbFormat::Classic => export_classic(books, &mut client, &source).await,
        CopyDbFormat::Flat => export_flat(&store, books, &mut client, &source).await,
    }?;
    client.close().await?;
    Ok(())
}

/// The PostgreSQL URL from `file`, or from stdin when there is none, with
/// the certificate file its `sslrootcert` names read into it. Registers what
/// it returns for log redaction.
///
/// # Errors
///
/// Returns when nothing can be read or the certificate file is unusable.
/// The message never holds the URL.
fn read_url(file: Option<&std::path::Path>) -> anyhow::Result<Zeroizing<String>> {
    let text = match file {
        Some(path) => Zeroizing::new(
            std::fs::read_to_string(path)
                .with_context(|| format!("reading the PostgreSQL URL from {}", path.display()))?,
        ),
        None => crate::secret_input::read_secret_stdin("PostgreSQL URL: ")?,
    };
    let url = text.lines().next().unwrap_or_default().trim();
    if url.is_empty() {
        anyhow::bail!("no PostgreSQL URL given (use --url-file, or write it to stdin)");
    }
    bookclerk_config::register_secret(url);
    let url = Zeroizing::new(bookclerk_config::inline_postgres_root_cert(url, None)?);
    bookclerk_config::register_secret(url.as_str());
    Ok(url)
}

/// Connects to the server `url` names.
///
/// # Errors
///
/// Returns when the URL is refused (cleartext to another machine) or the
/// connection fails.
async fn connect(url: &str) -> anyhow::Result<PgConnection> {
    use sea_orm::{DbErr, RuntimeErr};

    let transport = PgTransport::from_url(url)?;
    if transport.tls() == PgTls::Unverified {
        tracing::warn!(
            "the PostgreSQL server's certificate is not checked (sslmode=require); remove \
             sslmode, or add sslrootcert=<file> for a private authority"
        );
    }
    let options = transport
        .url()
        .parse()
        .map_err(|_| anyhow::anyhow!("the PostgreSQL URL has an unusable parameter"))?;
    PgConnection::connect_with(&transport.apply(options, None))
        .await
        .map_err(|err| {
            transport
                .explain(DbErr::Conn(RuntimeErr::SqlxError(err.into())))
                .into()
        })
}

/// Wipes classic Libation tables and inserts Books / LibraryBooks / contributors / series.
async fn export_classic(
    books: Vec<FlatBook>,
    client: &mut PgConnection,
    source: &std::path::Path,
) -> anyhow::Result<()> {
    sqlx::raw_sql(CLASSIC_DDL).execute(&mut *client).await?;

    let mut txn = client.begin().await?;
    let tx = &mut txn;
    // FK-safe wipe order.
    for table in [
        "BookCategory",
        "CategoryCategoryLadder",
        "SeriesBook",
        "BookContributor",
        "Supplement",
        "UserDefinedItem",
        "LibraryBooks",
        "Books",
        "CategoryLadders",
        "Categories",
        "Series",
        "Contributors",
    ] {
        execute!(tx, AssertSqlSafe(format!("DELETE FROM \"{table}\""))).await?;
    }

    // Seed empty contributor (classic EF HasData ContributorId = -1).
    execute!(
        tx,
        r#"INSERT INTO "Contributors" ("ContributorId", "Name", "AudibleContributorId")
           VALUES (-1, '', NULL)
           ON CONFLICT ("ContributorId") DO NOTHING"#
    )
    .await?;

    let mut contributor_ids: HashMap<String, i32> = HashMap::new();
    let mut series_ids: HashMap<String, i32> = HashMap::new();
    let mut next_contributor = 1i32;
    let mut next_series = 1i32;
    let mut book_count = 0usize;

    for book in &books {
        let book_id = i32::try_from(book.id)?;
        let content_type = content_kind_to_classic(&book.content_kind);
        let (title, subtitle) = split_title_subtitle(&book.title, book.subtitle.as_deref());
        let date_published = book.published_at.map(|d| d.naive_utc());
        let length = book.length_minutes.unwrap_or(0) as i32;

        execute!(
            tx,
            r#"INSERT INTO "Books" (
                "BookId", "AudibleProductId", "Title", "Subtitle", "Description",
                "LengthInMinutes", "ContentType", "Locale", "PictureId", "PictureLarge",
                "IsAbridged", "IsSpatial", "DatePublished", "Language",
                "Rating_OverallRating", "Rating_PerformanceRating", "Rating_StoryRating"
            ) VALUES ($1,$2,$3,$4,'',$5,$6,$7,NULL,NULL,$8,FALSE,$9,NULL,0,0,0)"#,
            &book_id,
            &book.product_id,
            &title,
            &subtitle,
            &length,
            &content_type,
            &book.marketplace,
            &book.is_abridged,
            &date_published
        )
        .await?;

        let date_added = book.purchased_at.unwrap_or(book.created_at).naive_utc();
        execute!(
            tx,
            r#"INSERT INTO "LibraryBooks" (
                "BookId", "DateAdded", "Account", "IsDeleted", "AbsentFromLastScan",
                "IncludedUntil", "IsAudiblePlus"
            ) VALUES ($1,$2,$3,FALSE,FALSE,NULL,FALSE)"#,
            &book_id,
            &date_added,
            &book.account_id
        )
        .await?;

        let book_status = AcquireStatus::parse(&book.acquire_status)
            .unwrap_or(AcquireStatus::NotAcquired)
            .to_classic();
        let pdf_status = AcquireStatus::parse(&book.pdf_status)
            .unwrap_or(AcquireStatus::NotAcquired)
            .to_classic();
        let tags = book.tags.clone().unwrap_or_default();
        let rating_o = book.rating_overall.unwrap_or(0.0);
        let rating_p = book.rating_performance.unwrap_or(0.0);
        let rating_s = book.rating_story.unwrap_or(0.0);
        execute!(
            tx,
            r#"INSERT INTO "UserDefinedItem" (
                "BookId", "LastDownloaded", "LastDownloadedVersion", "LastDownloadedFormat",
                "LastDownloadedFileVersion", "Tags",
                "Rating_OverallRating", "Rating_PerformanceRating", "Rating_StoryRating",
                "BookStatus", "PdfStatus", "IsFinished"
            ) VALUES ($1,NULL,NULL,NULL,NULL,$2,$3,$4,$5,$6,$7,$8)"#,
            &book_id,
            &tags,
            &rating_o,
            &rating_p,
            &rating_s,
            &book_status,
            &pdf_status,
            &book.is_finished
        )
        .await?;

        // Authors / narrators: keep the SQLite display string as one Contributor
        // name. Sync joins people with ", ", so splitting on commas would corrupt
        // legitimate names ("Last, First", "Name, PhD"). Classic AuthorNames is
        // also a ", "-joined display string, so a single contributor preserves
        // round-trip text; Audible re-scan recreates per-person rows when needed.
        for (role, names) in [
            (1i32, book.authors.as_deref()),
            (2i32, book.narrators.as_deref()),
        ] {
            let Some(name) = names.map(str::trim).filter(|s| !s.is_empty()) else {
                continue;
            };
            let cid = if let Some(id) = contributor_ids.get(name) {
                *id
            } else {
                let id = next_contributor;
                next_contributor += 1;
                execute!(
                    tx,
                    r#"INSERT INTO "Contributors" ("ContributorId", "Name", "AudibleContributorId")
                       VALUES ($1,$2,NULL)"#,
                    &id,
                    &name
                )
                .await?;
                contributor_ids.insert(name.to_string(), id);
                id
            };
            execute!(
                tx,
                r#"INSERT INTO "BookContributor" ("BookId", "ContributorId", "Role", "Order")
                   VALUES ($1,$2,$3,0)
                   ON CONFLICT DO NOTHING"#,
                &book_id,
                &cid,
                &role
            )
            .await?;
        }

        if let Some(series_name) = book.series.as_deref().filter(|s| !s.is_empty()) {
            let series_key = book
                .series_asin
                .clone()
                .unwrap_or_else(|| format!("name:{series_name}"));
            let sid = if let Some(id) = series_ids.get(&series_key) {
                *id
            } else {
                let id = next_series;
                next_series += 1;
                let audible_id = book
                    .series_asin
                    .clone()
                    .unwrap_or_else(|| format!("GEN-{id}"));
                execute!(
                    tx,
                    r#"INSERT INTO "Series" ("SeriesId", "AudibleSeriesId", "Name")
                       VALUES ($1,$2,$3)"#,
                    &id,
                    &audible_id,
                    &series_name
                )
                .await?;
                series_ids.insert(series_key, id);
                id
            };
            // Classic clears series order on podcast parents.
            let order: Option<String> = if book.content_kind == "podcast" {
                None
            } else {
                book.series_index.clone()
            };
            execute!(
                tx,
                r#"INSERT INTO "SeriesBook" ("SeriesId", "BookId", "Order")
                   VALUES ($1,$2,$3)
                   ON CONFLICT DO NOTHING"#,
                &sid,
                &book_id,
                &order
            )
            .await?;
        }

        book_count += 1;
    }

    // Explicit BookId / SeriesId inserts leave SERIAL sequences at 1; advance
    // them so later Classic/EF inserts do not collide on primary keys.
    reset_serial_sequence(tx, "Books", "BookId", true).await?;
    reset_serial_sequence(tx, "Series", "SeriesId", true).await?;
    reset_serial_sequence(tx, "Categories", "CategoryId", true).await?;
    reset_serial_sequence(tx, "CategoryLadders", "CategoryLadderId", true).await?;
    reset_serial_sequence(tx, "Supplement", "SupplementId", true).await?;

    txn.commit().await?;
    println!(
        "copied {book_count} book(s) from {} to postgres (classic Libation schema)",
        source.display()
    );
    Ok(())
}

/// Recreates the flat `accounts` / `books` / `saved_filters` tables: accounts
/// and saved filters as the library lists them, `books` from its titles.
async fn export_flat(
    store: &bookclerk_library::LibraryStore,
    books: Vec<FlatBook>,
    client: &mut PgConnection,
    source: &std::path::Path,
) -> anyhow::Result<()> {
    sqlx::raw_sql(
        r#"
        CREATE TABLE IF NOT EXISTS accounts (
            id SERIAL PRIMARY KEY,
            account_id TEXT NOT NULL UNIQUE,
            source TEXT NOT NULL DEFAULT 'audible',
            marketplace TEXT NOT NULL,
            label TEXT,
            scan_enabled BOOLEAN NOT NULL DEFAULT TRUE,
            created_at TIMESTAMPTZ NOT NULL,
            updated_at TIMESTAMPTZ NOT NULL
        );
        CREATE TABLE IF NOT EXISTS books (
            id SERIAL PRIMARY KEY,
            uuid TEXT NOT NULL UNIQUE,
            source TEXT NOT NULL DEFAULT 'audible',
            account_id TEXT NOT NULL,
            product_id TEXT NOT NULL,
            asin TEXT,
            isbn TEXT,
            marketplace TEXT NOT NULL,
            title TEXT NOT NULL,
            authors TEXT,
            narrators TEXT,
            series TEXT,
            series_index TEXT,
            series_asin TEXT,
            acquire_status TEXT NOT NULL,
            storage_key TEXT,
            error_message TEXT,
            purchased_at TIMESTAMPTZ,
            tags TEXT,
            rating_overall REAL,
            rating_performance REAL,
            rating_story REAL,
            is_finished BOOLEAN NOT NULL DEFAULT FALSE,
            pdf_status TEXT NOT NULL,
            pdf_storage_key TEXT,
            publisher TEXT,
            length_minutes INTEGER,
            is_abridged BOOLEAN NOT NULL DEFAULT FALSE,
            content_kind TEXT NOT NULL DEFAULT 'book',
            categories TEXT,
            subtitle TEXT,
            published_at TIMESTAMPTZ,
            created_at TIMESTAMPTZ NOT NULL,
            updated_at TIMESTAMPTZ NOT NULL,
            UNIQUE (source, account_id, product_id)
        );
        CREATE TABLE IF NOT EXISTS saved_filters (
            id SERIAL PRIMARY KEY,
            name TEXT NOT NULL UNIQUE,
            query TEXT NOT NULL,
            created_at TIMESTAMPTZ NOT NULL,
            updated_at TIMESTAMPTZ NOT NULL
        );
        "#,
    )
    .execute(&mut *client)
    .await?;

    let mut txn = client.begin().await?;
    let tx = &mut txn;
    execute!(tx, "DELETE FROM books").await?;
    execute!(tx, "DELETE FROM accounts").await?;
    execute!(tx, "DELETE FROM saved_filters").await?;

    let mut acct_count = 0usize;
    for account in store.list_accounts().await? {
        execute!(
            tx,
            "INSERT INTO accounts (account_id, source, marketplace, label, scan_enabled, created_at, updated_at)
             VALUES ($1, $2, $3, $4, $5, $6, $7)",
            &account.account_id,
            &account.source,
            &account.marketplace,
            &account.label,
            account.scan_enabled,
            account.created_at,
            account.updated_at,
        )
        .await?;
        acct_count += 1;
    }

    let mut book_count = 0usize;
    for book in books {
        execute!(tx, "INSERT INTO books (
                uuid, source, account_id, product_id, asin, isbn, marketplace, title, authors,
                narrators, series, series_index, series_asin, acquire_status, storage_key,
                error_message, purchased_at, tags, rating_overall, rating_performance,
                rating_story, is_finished, pdf_status, pdf_storage_key, publisher,
                length_minutes, is_abridged, content_kind, categories, subtitle, published_at,
                created_at, updated_at
            ) VALUES (
                $1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18,$19,$20,$21,$22,$23,$24,$25,$26,$27,$28,$29,$30,$31,$32,$33
            )", &book.uuid,
                &book.source,
                &book.account_id,
                &book.product_id,
                &book.asin,
                &book.isbn,
                &book.marketplace,
                &book.title,
                &book.authors,
                &book.narrators,
                &book.series,
                &book.series_index,
                &book.series_asin,
                &book.acquire_status,
                &book.storage_key,
                &book.error_message,
                book.purchased_at,
                &book.tags,
                &book.rating_overall,
                &book.rating_performance,
                &book.rating_story,
                &book.is_finished,
                &book.pdf_status,
                &book.pdf_storage_key,
                &book.publisher,
                &book.length_minutes,
                &book.is_abridged,
                &book.content_kind,
                &book.categories,
                &book.subtitle,
                book.published_at,
                book.created_at,
                book.updated_at)
        .await?;
        book_count += 1;
    }

    for filter in store.list_saved_filters().await? {
        execute!(
            tx,
            "INSERT INTO saved_filters (name, query, created_at, updated_at) VALUES ($1, $2, $3, $4)",
            &filter.name,
            &filter.query,
            filter.created_at,
            filter.updated_at,
        )
        .await?;
    }

    reset_serial_sequence(tx, "accounts", "id", false).await?;
    reset_serial_sequence(tx, "books", "id", false).await?;
    reset_serial_sequence(tx, "saved_filters", "id", false).await?;

    txn.commit().await?;
    println!(
        "copied {acct_count} account(s) and {book_count} book(s) from {} to postgres (flat schema)",
        source.display()
    );
    Ok(())
}

#[derive(Debug)]
/// One account title, as either export format writes it.
struct FlatBook {
    /// Position of the title in the export, from 1; classic `BookId`.
    id: i64,
    /// The account's holding id (unique per account title).
    uuid: String,
    /// Source plugin id; missing SQLite values become `audible`.
    source: String,
    /// Owning store account id.
    account_id: String,
    /// Storefront product / SKU id.
    product_id: String,
    /// Amazon ASIN when the storefront exposed one.
    asin: Option<String>,
    /// ISBN when the storefront exposed one.
    isbn: Option<String>,
    /// Storefront marketplace / locale (classic `Locale`).
    marketplace: String,
    /// Primary title; may still contain a `: ` subtitle split.
    title: String,
    /// Display author string (not split on commas).
    authors: Option<String>,
    /// Display narrator string (not split on commas).
    narrators: Option<String>,
    /// Series name when applicable.
    series: Option<String>,
    /// Series sequence label; cleared for podcast parents in classic export.
    series_index: Option<String>,
    /// Audible series ASIN, or a generated `name:` key when absent.
    series_asin: Option<String>,
    /// Acquire status string parsed into classic `BookStatus`.
    acquire_status: String,
    /// Destination object key for the primary audio file.
    storage_key: Option<String>,
    /// Last acquire error text when the download failed.
    error_message: Option<String>,
    /// Purchase / library-add time (UTC); falls back to `created_at` for classic `DateAdded`.
    purchased_at: Option<chrono::DateTime<chrono::Utc>>,
    /// Operator tags as a single stored string.
    tags: Option<String>,
    /// Overall rating when set (classic `Rating_OverallRating`).
    rating_overall: Option<f32>,
    /// Performance rating when set.
    rating_performance: Option<f32>,
    /// Story rating when set.
    rating_story: Option<f32>,
    /// Whether the listener marked the title finished.
    is_finished: bool,
    /// Companion-PDF acquire status string.
    pdf_status: String,
    /// Destination object key for the companion PDF.
    pdf_storage_key: Option<String>,
    /// Publisher name when known.
    publisher: Option<String>,
    /// Runtime in whole minutes (classic `LengthInMinutes`).
    length_minutes: Option<i64>,
    /// Whether the edition is abridged.
    is_abridged: bool,
    /// Content classification (`book`, `podcast`, …).
    content_kind: String,
    /// Category / genre labels as a single stored string.
    categories: Option<String>,
    /// Subtitle when stored separately from `title`.
    subtitle: Option<String>,
    /// Publication time (UTC) when known.
    published_at: Option<chrono::DateTime<chrono::Utc>>,
    /// Row creation time (UTC); unparseable SQLite values become now.
    created_at: chrono::DateTime<chrono::Utc>,
    /// Row update time (UTC); unparseable SQLite values become now.
    updated_at: chrono::DateTime<chrono::Utc>,
}

/// Reads every account title from the library model, in holding order.
///
/// Per-person state (tags, ratings, finished) belongs to people, not to an
/// account title, so it is left empty, as `export libation` does without
/// `--user`. A title that has no purchase or added time takes the time of
/// the export for its row times.
///
/// # Errors
///
/// Returns an error when a page of titles cannot be read, or the library
/// holds more titles than a classic `BookId` can number.
async fn load_flat_books(store: &bookclerk_library::LibraryStore) -> anyhow::Result<Vec<FlatBook>> {
    let now = chrono::Utc::now();
    let titles = store.all_acquire_titles(None).await?;
    let mut out = Vec::with_capacity(titles.len());
    for (index, title) in titles.into_iter().enumerate() {
        let id = i64::try_from(index)?
            .checked_add(1)
            .ok_or_else(|| anyhow::anyhow!("too many titles to number"))?;
        let created_at = title.added_at.or(title.purchased_at).unwrap_or(now);
        out.push(FlatBook {
            id,
            uuid: title.holding_id,
            source: title.source,
            account_id: title.account_id,
            product_id: title.product_id,
            asin: title.asin,
            isbn: title.isbn,
            marketplace: title.marketplace,
            title: title.title,
            authors: title.authors,
            narrators: title.narrators,
            series: title.series,
            series_index: title.series_index,
            series_asin: title.series_product_id,
            acquire_status: title.status.as_str().to_string(),
            storage_key: title.storage_key,
            error_message: None,
            purchased_at: title.purchased_at,
            tags: None,
            rating_overall: None,
            rating_performance: None,
            rating_story: None,
            is_finished: false,
            pdf_status: title.pdf_status.as_str().to_string(),
            pdf_storage_key: title.pdf_storage_key,
            publisher: title.publisher,
            length_minutes: title.length_minutes,
            is_abridged: title.is_abridged,
            content_kind: title.content_kind.to_string(),
            categories: title.categories,
            subtitle: title.subtitle,
            published_at: title.published_at,
            created_at,
            updated_at: created_at,
        });
    }
    Ok(out)
}

/// Prefers an explicit subtitle, otherwise splits `title` on the first `: `.
fn split_title_subtitle(title: &str, subtitle: Option<&str>) -> (String, String) {
    if let Some(sub) = subtitle.filter(|s| !s.trim().is_empty()) {
        return (title.to_string(), sub.trim().to_string());
    }
    if let Some((t, s)) = title.split_once(": ") {
        (t.to_string(), s.to_string())
    } else {
        (title.to_string(), String::new())
    }
}

/// Advance a SERIAL sequence to at least `MAX(column)` after bulk inserts that
/// supplied explicit primary keys (otherwise the next DEFAULT insert collides).
///
/// `table` / `column` must be trusted identifiers from this module.
async fn reset_serial_sequence(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    table: &str,
    column: &str,
    quoted: bool,
) -> anyhow::Result<()> {
    let (seq_table, max_expr, from_table) = if quoted {
        (
            format!("\"{table}\""),
            format!("MAX(\"{column}\")"),
            format!("\"{table}\""),
        )
    } else {
        (
            table.to_string(),
            format!("MAX({column})"),
            table.to_string(),
        )
    };
    let sql = format!(
        "SELECT setval(\
            pg_get_serial_sequence('{seq_table}', '{column}'), \
            COALESCE((SELECT {max_expr} FROM {from_table}), 1), \
            true\
        )"
    );
    match execute!(tx, AssertSqlSafe(sql)).await {
        Ok(_) => Ok(()),
        // No sequence yet (table empty / not SERIAL) — nothing to fix.
        Err(err) if err.to_string().contains("null value") => Ok(()),
        Err(err) => Err(err.into()),
    }
}

/// `CREATE TABLE IF NOT EXISTS` DDL for the classic Libation EF / Postgres schema.
const CLASSIC_DDL: &str = r#"
CREATE TABLE IF NOT EXISTS "Books" (
    "BookId" SERIAL PRIMARY KEY,
    "AudibleProductId" TEXT NOT NULL,
    "Title" TEXT NOT NULL,
    "Subtitle" TEXT NOT NULL DEFAULT '',
    "Description" TEXT NOT NULL DEFAULT '',
    "LengthInMinutes" INTEGER NOT NULL DEFAULT 0,
    "ContentType" INTEGER NOT NULL DEFAULT 1,
    "Locale" TEXT NOT NULL,
    "PictureId" TEXT,
    "PictureLarge" TEXT,
    "IsAbridged" BOOLEAN NOT NULL DEFAULT FALSE,
    "IsSpatial" BOOLEAN NOT NULL DEFAULT FALSE,
    "DatePublished" TIMESTAMP WITHOUT TIME ZONE,
    "Language" TEXT,
    "Rating_OverallRating" REAL NOT NULL DEFAULT 0,
    "Rating_PerformanceRating" REAL NOT NULL DEFAULT 0,
    "Rating_StoryRating" REAL NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS "IX_Books_AudibleProductId" ON "Books" ("AudibleProductId");

CREATE TABLE IF NOT EXISTS "Contributors" (
    "ContributorId" INTEGER PRIMARY KEY,
    "Name" TEXT NOT NULL,
    "AudibleContributorId" TEXT
);

CREATE TABLE IF NOT EXISTS "Series" (
    "SeriesId" SERIAL PRIMARY KEY,
    "AudibleSeriesId" TEXT NOT NULL,
    "Name" TEXT
);
CREATE INDEX IF NOT EXISTS "IX_Series_AudibleSeriesId" ON "Series" ("AudibleSeriesId");

CREATE TABLE IF NOT EXISTS "Categories" (
    "CategoryId" SERIAL PRIMARY KEY,
    "AudibleCategoryId" TEXT NOT NULL,
    "Name" TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS "CategoryLadders" (
    "CategoryLadderId" SERIAL PRIMARY KEY
);

CREATE TABLE IF NOT EXISTS "LibraryBooks" (
    "BookId" INTEGER PRIMARY KEY REFERENCES "Books"("BookId") ON DELETE CASCADE,
    "DateAdded" TIMESTAMP WITHOUT TIME ZONE NOT NULL,
    "Account" TEXT NOT NULL,
    "IsDeleted" BOOLEAN NOT NULL DEFAULT FALSE,
    "AbsentFromLastScan" BOOLEAN NOT NULL DEFAULT FALSE,
    "IncludedUntil" TIMESTAMP WITHOUT TIME ZONE,
    "IsAudiblePlus" BOOLEAN NOT NULL DEFAULT FALSE
);

CREATE TABLE IF NOT EXISTS "UserDefinedItem" (
    "BookId" INTEGER PRIMARY KEY REFERENCES "Books"("BookId") ON DELETE CASCADE,
    "LastDownloaded" TIMESTAMP WITHOUT TIME ZONE,
    "LastDownloadedVersion" TEXT,
    "LastDownloadedFormat" BIGINT,
    "LastDownloadedFileVersion" TEXT,
    "Tags" TEXT NOT NULL DEFAULT '',
    "Rating_OverallRating" REAL NOT NULL DEFAULT 0,
    "Rating_PerformanceRating" REAL NOT NULL DEFAULT 0,
    "Rating_StoryRating" REAL NOT NULL DEFAULT 0,
    "BookStatus" INTEGER NOT NULL DEFAULT 0,
    "PdfStatus" INTEGER,
    "IsFinished" BOOLEAN NOT NULL DEFAULT FALSE
);

CREATE TABLE IF NOT EXISTS "Supplement" (
    "SupplementId" SERIAL PRIMARY KEY,
    "BookId" INTEGER NOT NULL REFERENCES "Books"("BookId") ON DELETE CASCADE,
    "Url" TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS "BookContributor" (
    "BookId" INTEGER NOT NULL REFERENCES "Books"("BookId") ON DELETE CASCADE,
    "ContributorId" INTEGER NOT NULL REFERENCES "Contributors"("ContributorId") ON DELETE CASCADE,
    "Role" INTEGER NOT NULL,
    "Order" SMALLINT NOT NULL DEFAULT 0,
    PRIMARY KEY ("BookId", "ContributorId", "Role")
);

CREATE TABLE IF NOT EXISTS "SeriesBook" (
    "SeriesId" INTEGER NOT NULL REFERENCES "Series"("SeriesId") ON DELETE CASCADE,
    "BookId" INTEGER NOT NULL REFERENCES "Books"("BookId") ON DELETE CASCADE,
    "Order" TEXT,
    PRIMARY KEY ("SeriesId", "BookId")
);

CREATE TABLE IF NOT EXISTS "BookCategory" (
    "BookId" INTEGER NOT NULL REFERENCES "Books"("BookId") ON DELETE CASCADE,
    "CategoryLadderId" INTEGER NOT NULL REFERENCES "CategoryLadders"("CategoryLadderId") ON DELETE CASCADE,
    PRIMARY KEY ("BookId", "CategoryLadderId")
);

CREATE TABLE IF NOT EXISTS "CategoryCategoryLadder" (
    "_categoriesCategoryId" INTEGER NOT NULL REFERENCES "Categories"("CategoryId") ON DELETE CASCADE,
    "_categoryLaddersCategoryLadderId" INTEGER NOT NULL REFERENCES "CategoryLadders"("CategoryLadderId") ON DELETE CASCADE,
    PRIMARY KEY ("_categoriesCategoryId", "_categoryLaddersCategoryLadderId")
);
"#;

#[cfg(test)]
mod tests {
    use super::{load_flat_books, split_title_subtitle};
    use bookclerk_library::{AcquireStatus, LibraryStore, NewBook};
    use sqlx::{AssertSqlSafe, Connection as _};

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
        let missing = dir.path().join("ca.pem");
        for text in [
            String::new(),
            format!(
                "postgres://u:hunter2-b@db/lib?sslrootcert={}",
                missing.display()
            ),
        ] {
            let err = format!("{:#}", read(&text).unwrap_err());
            assert!(!err.contains("hunter2"), "{err}");
        }
    }

    /// A server on another machine is refused in cleartext before anything
    /// is dialled.
    #[tokio::test]
    async fn a_cleartext_export_to_another_machine_is_refused() {
        let err = super::connect("postgres://u:hunter2@db.example.com/lib?sslmode=disable")
            .await
            .unwrap_err()
            .to_string();
        assert!(err.contains("sslmode=disable is refused"), "{err}");
        assert!(!err.contains("hunter2"), "{err}");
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
        let mut dune = NewBook::minimal("B0DUNE", "a-acct", "us", "Dune: Deluxe");
        dune.authors = Some("Frank Herbert".into());
        dune.series = Some("Dune".into());
        dune.length_minutes = Some(1260);
        dune.purchased_at = Some(chrono::Utc::now());
        store.upsert_book(&dune).await.unwrap();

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
                 WHERE b.length_minutes = 1260 AND b.purchased_at IS NOT NULL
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
}
