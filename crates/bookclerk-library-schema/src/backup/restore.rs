//! Complete per-unit replacement restore from a verified recovery point.

use std::collections::BTreeMap;

use bookclerk_plugin_abi::{
    parse_create_index_sql, parse_create_table_schema, DbIdentityHighWater, SqlTypeEnv,
    SQL_CATALOG_TABLE, SQL_DDL_TABLE, SQL_IDENTITY_TABLE, SQL_SCHEMA_TABLE,
};
use sea_orm::{ConnectionTrait, DatabaseConnection, StreamTrait, TransactionTrait};

use super::capture::plugin_canonical_schema_from_ddl_catalog;
use super::encode::CanonicalObject;
use super::repository::BackupRepository;
use super::schema::{library_canonical_schema, sort_tables_by_foreign_keys};
use super::util::{
    backup_assert_restore_constraints, backup_drop_user_relations, backup_import_identity,
    backup_list_user_relations, backup_prepare_unit_restore, exec_bound, ident_ok, table_exists,
};
use super::verify::{load_admitted_schema, verify_unit};
use super::{
    BackupUnit, CanonicalDatabaseSchema, CanonicalRestoreKind, CanonicalRestoreOpts,
    CanonicalTableSchema, IdentityHighWater, LIBRARY_SKIP_TABLES, MAX_CANONICAL_SCHEMA_TABLES,
};
use crate::error::{LibraryError, Result};

/// Destructively replaces one logical database with `unit`. Never merges.
///
/// Verifies every referenced object before the first `DROP`. Plugin restore
/// rebuilds catalog companions from admitted SQL. It does not run plugin-owned
/// migrations. When `preserve_plugin_registry` is true, library restore does
/// not drop or replay `plugin_databases` (environment-local placement).
/// Row inserts are parameterized canonical Bookclerk SQL (`?` + typed
/// `DbValue` binds); adapters lower placeholders at the execute edge.
/// SQLite restore defers foreign keys on the restore transaction and runs
/// `PRAGMA foreign_key_check` before commit. It never toggles
/// `PRAGMA foreign_keys` on the pool connection.
///
/// # Errors
///
/// Returns when validation fails, the adapter cannot provide complete unit
/// replacement, a bind/payload/request budget is exceeded, or DDL/DML cannot
/// be applied.
pub async fn restore_backup_unit(
    db: &DatabaseConnection,
    repo: &BackupRepository,
    unit: &BackupUnit,
    kind: CanonicalRestoreKind,
    opts: &CanonicalRestoreOpts,
    preserve_plugin_registry: bool,
) -> Result<()> {
    if !opts.atomic_unit_restore {
        return Err(LibraryError::Schema(
            "database adapter does not advertise atomicUnitRestore; \
             restore of this backend is unsupported"
                .into(),
        ));
    }
    verify_unit(repo, unit)?;
    let schema = load_admitted_schema(repo, unit)?;
    let identity = load_identity(repo, unit)?;
    if let Some(handles) = &opts.handles {
        return restore_staged(
            db,
            handles.as_ref(),
            repo,
            unit,
            &schema,
            &identity,
            kind,
            opts,
            preserve_plugin_registry,
        )
        .await;
    }
    let extra_drop = if kind == CanonicalRestoreKind::PluginBinding {
        match plugin_canonical_schema_from_ddl_catalog(db).await {
            Ok(live) => live.table_names(),
            Err(err) => {
                let msg = err.to_string();
                if msg.contains("no durable canonical DDL catalog")
                    || msg.contains(&format!("plugin backup cannot read `{SQL_DDL_TABLE}`"))
                {
                    if binding_has_user_tables(db, opts.adapter.as_ref()).await? {
                        return Err(LibraryError::Schema(format!(
                            "plugin database has no durable canonical DDL catalog (`{SQL_DDL_TABLE}`); \
                             reset or recreate the binding — Bookclerk will not merge captured schema \
                             onto an unknown existing database"
                        )));
                    }
                    Vec::new()
                } else {
                    return Err(err);
                }
            }
        }
    } else {
        Vec::new()
    };
    // SQLite `PRAGMA foreign_keys` is per physical connection. Do not toggle it on
    // `db`: a pooled adapter may run OFF/ON on a different connection than `begin()`,
    // leaking OFF onto later writes or leaving the restore txn with FKs still ON.
    // The adapter defers checks on the restore transaction, then asserts constraints
    // before commit. Changing `foreign_keys` inside an open transaction is a no-op.
    // Restore runs on the adapter's restore connection, which the SQL
    // contract requires to accept one interactive transaction per unit.
    #[allow(clippy::disallowed_methods)]
    let txn = db.begin().await.map_err(LibraryError::from_db_err)?;
    backup_prepare_unit_restore(&txn, opts.adapter.as_ref()).await?;
    match restore_unit_on(
        &txn,
        repo,
        unit,
        &schema,
        &identity,
        kind,
        opts,
        &extra_drop,
        preserve_plugin_registry,
    )
    .await
    {
        Ok(()) => {
            if let Err(err) = backup_assert_restore_constraints(&txn, opts.adapter.as_ref()).await {
                let _ = txn.rollback().await;
                return Err(err);
            }
            txn.commit().await.map_err(LibraryError::from_db_err)?;
            Ok(())
        }
        Err(err) => {
            let _ = txn.rollback().await;
            Err(err)
        }
    }
}

/// Restores `unit` into a fresh adapter staging unit, checks it, and has the
/// adapter swap it in atomically.
///
/// The live unit is not written until the swap: a failure anywhere before it
/// discards the staging unit and leaves the live unit exactly as it was.
/// When `preserve_plugin_registry` is set for a library restore, the staged
/// `plugin_databases` table receives the live rows (environment-local
/// placement) instead of the captured ones.
///
/// # Errors
///
/// Returns when the adapter cannot stage or swap, a constraint fails, or a
/// statement is refused; the live unit is then unchanged.
#[allow(clippy::too_many_arguments)]
async fn restore_staged(
    db: &DatabaseConnection,
    handles: &dyn super::handles::AdapterUnitHandles,
    repo: &BackupRepository,
    unit: &BackupUnit,
    schema: &CanonicalDatabaseSchema,
    identity: &BTreeMap<String, IdentityHighWater>,
    kind: CanonicalRestoreKind,
    opts: &CanonicalRestoreOpts,
    preserve_plugin_registry: bool,
) -> Result<()> {
    let live_registry = if kind == CanonicalRestoreKind::Library
        && preserve_plugin_registry
        && table_exists(db, "plugin_databases").await?
    {
        Some(read_registry_rows(db, schema, opts).await?)
    } else {
        None
    };
    let staged = handles.open_staged_unit().await?;
    if !staged.replaces_in_place && !handles.can_rebind() {
        let _ = staged.control.close().await;
        return Err(LibraryError::Schema(
            "this database adapter restores into a new unit, which this host \
             cannot rebind here; the live database is unchanged"
                .into(),
        ));
    }
    let staged_opts = CanonicalRestoreOpts {
        adapter: Some(staged.ops.clone()),
        handles: None,
        ..opts.clone()
    };
    let loaded = async {
        load_unit_on(
            &staged.conn,
            repo,
            unit,
            schema,
            identity,
            kind,
            &staged_opts,
        )
        .await?;
        if let Some((table, rows)) = &live_registry {
            replace_registry_rows(&staged.conn, table, rows, &staged_opts).await?;
        }
        backup_assert_restore_constraints(&staged.conn, staged_opts.adapter.as_ref()).await
    }
    .await;
    if let Err(err) = loaded {
        let _ = staged.control.close().await;
        return Err(err);
    }
    let commit = staged.control.commit().await?;
    match (staged.replaces_in_place, commit.unit_ref.is_empty()) {
        (true, true) => Ok(()),
        (false, false) => handles.rebind(&commit.unit_ref).await,
        (true, false) => Err(LibraryError::Schema(format!(
            "the adapter swapped the staged unit in place but named a new unit `{}`",
            commit.unit_ref
        ))),
        (false, true) => Err(LibraryError::Schema(
            "the adapter committed a staged unit into a new unit but did not name it".into(),
        )),
    }
}

/// Loads `unit` into an empty database on `conn`: DDL, rows in foreign-key
/// order, indexes, then identity.
async fn load_unit_on<C>(
    conn: &C,
    repo: &BackupRepository,
    unit: &BackupUnit,
    schema: &CanonicalDatabaseSchema,
    identity: &BTreeMap<String, IdentityHighWater>,
    kind: CanonicalRestoreKind,
    opts: &CanonicalRestoreOpts,
) -> Result<()>
where
    C: ConnectionTrait + StreamTrait,
{
    for table in &schema.tables {
        apply_canonical_ddl(conn, &table.create_sql, kind, opts).await?;
    }
    let ordered = sort_tables_by_foreign_keys(schema.tables.clone())?;
    for table in &ordered {
        restore_table_rows(conn, repo, unit, table, opts).await?;
    }
    for index in &schema.indexes {
        apply_canonical_ddl(conn, &index.canonical_sql, kind, opts).await?;
    }
    restore_identity(conn, identity, opts).await
}

/// Most live `plugin_databases` rows a restore carries into the staged unit.
const MAX_REGISTRY_ROWS: u32 = 10_000;

/// Live `plugin_databases` rows, with the captured table definition they are
/// re-inserted under.
type RegistryRows = (
    CanonicalTableSchema,
    Vec<Vec<bookclerk_plugin_abi::DbValue>>,
);

/// Reads every live `plugin_databases` row in the captured column order.
///
/// # Errors
///
/// Returns when the captured schema has no registry table or the read fails.
async fn read_registry_rows(
    db: &DatabaseConnection,
    schema: &CanonicalDatabaseSchema,
    opts: &CanonicalRestoreOpts,
) -> Result<RegistryRows> {
    let table = schema
        .tables
        .iter()
        .find(|t| is_registry_table(&t.parsed.table))
        .cloned()
        .ok_or_else(|| {
            LibraryError::Schema(
                "backup has no plugin_databases table to keep live placement in".into(),
            )
        })?;
    let columns: Vec<String> = table
        .parsed
        .columns
        .iter()
        .map(|(name, _)| name.clone())
        .collect();
    for col in &columns {
        if !ident_ok(col) {
            return Err(LibraryError::Schema(format!(
                "restore refuses unsafe column `plugin_databases.{col}`"
            )));
        }
    }
    let types: Vec<_> = table
        .parsed
        .columns
        .iter()
        .map(|(_, ty)| super::schema::sql_type_to_db_type(*ty))
        .collect();
    let order_sql = super::schema::canonical_order_by_sql(&table.parsed);
    let mut env = SqlTypeEnv::new();
    env.insert_table(
        table.parsed.table.clone(),
        table.parsed.columns.iter().cloned(),
    );
    let cap = usize::try_from(MAX_REGISTRY_ROWS).unwrap_or(usize::MAX);
    // Page within the adapter's negotiated row limit, halving on a page whose
    // bytes overflow, so a large registry is read whole rather than refused.
    let mut page = opts.max_result_rows.clamp(1, MAX_REGISTRY_ROWS);
    let mut rows = Vec::new();
    loop {
        let sql = format!(
            "SELECT {} FROM {} ORDER BY {order_sql} LIMIT {page} OFFSET {}",
            columns.join(", "),
            table.parsed.table,
            rows.len(),
        );
        let batch =
            match super::capture::capture_table_page(db, &sql, &env, page, &columns, &types, false)
                .await
            {
                Ok(batch) => batch,
                Err(err) if page > 1 && super::capture::result_bytes_exceeded(&err.to_string()) => {
                    page = (page / 2).max(1);
                    continue;
                }
                Err(err) => return Err(err),
            };
        let last = batch.len() < usize::try_from(page).unwrap_or(usize::MAX);
        rows.extend(batch);
        if rows.len() >= cap {
            return Err(LibraryError::Schema(format!(
                "plugin_databases has {MAX_REGISTRY_ROWS} or more rows; restore keeps at most \
                 {MAX_REGISTRY_ROWS} live placements"
            )));
        }
        if last {
            break;
        }
    }
    Ok((table, rows))
}

/// Replaces the staged registry rows with the live ones.
async fn replace_registry_rows<C>(
    conn: &C,
    table: &CanonicalTableSchema,
    rows: &[Vec<bookclerk_plugin_abi::DbValue>],
    opts: &CanonicalRestoreOpts,
) -> Result<()>
where
    C: ConnectionTrait + StreamTrait,
{
    let name = table.parsed.table.as_str();
    let mut type_env = SqlTypeEnv::new();
    type_env.insert_table(
        table.parsed.table.clone(),
        table.parsed.columns.iter().cloned(),
    );
    exec_bound(
        conn,
        opts,
        &format!("DELETE FROM {name}"),
        Vec::new(),
        type_env.clone(),
    )
    .await?;
    let columns: Vec<String> = table
        .parsed
        .columns
        .iter()
        .map(|(c, _)| c.clone())
        .collect();
    for row in rows {
        let insert = insert_sql(name, &columns, row.len())?;
        exec_bound(conn, opts, &insert, row.clone(), type_env.clone()).await?;
    }
    Ok(())
}

/// Replay one unit onto `conn`: drop owned schema, apply DDL, load rows, restore identity.
#[allow(clippy::too_many_arguments)]
async fn restore_unit_on<C>(
    conn: &C,
    repo: &BackupRepository,
    unit: &BackupUnit,
    schema: &CanonicalDatabaseSchema,
    identity: &BTreeMap<String, IdentityHighWater>,
    kind: CanonicalRestoreKind,
    opts: &CanonicalRestoreOpts,
    extra_drop: &[String],
    preserve_plugin_registry: bool,
) -> Result<()>
where
    C: ConnectionTrait + StreamTrait,
{
    let preserve_registry = kind == CanonicalRestoreKind::Library
        && preserve_plugin_registry
        && table_exists(conn, "plugin_databases").await?;
    drop_owned_schema(
        conn,
        schema,
        kind,
        extra_drop,
        preserve_registry,
        opts.adapter.as_ref(),
    )
    .await?;
    for table in &schema.tables {
        if preserve_registry && is_registry_table(&table.parsed.table) {
            continue;
        }
        apply_canonical_ddl(conn, &table.create_sql, kind, opts).await?;
    }
    let ordered = sort_tables_by_foreign_keys(schema.tables.clone())?;
    for table in &ordered {
        if preserve_registry && is_registry_table(&table.parsed.table) {
            continue;
        }
        restore_table_rows(conn, repo, unit, table, opts).await?;
    }
    for index in &schema.indexes {
        if preserve_registry && is_registry_table(&index.table) {
            continue;
        }
        apply_canonical_ddl(conn, &index.canonical_sql, kind, opts).await?;
    }
    restore_identity(conn, identity, opts).await?;
    Ok(())
}

/// Insert every chunk of `table` using parameterized typed `DbValue` cells.
async fn restore_table_rows<C>(
    conn: &C,
    repo: &BackupRepository,
    unit: &BackupUnit,
    table: &CanonicalTableSchema,
    opts: &CanonicalRestoreOpts,
) -> Result<()>
where
    C: ConnectionTrait + StreamTrait,
{
    let name = table.parsed.table.as_str();
    let Some(meta) = unit.tables.iter().find(|t| t.name == name) else {
        if is_registry_table(name) {
            return Ok(());
        }
        return Err(LibraryError::Schema(format!(
            "backup unit is missing table `{name}` (empty tables still require a BackupTable entry)"
        )));
    };
    for digest in &meta.chunks {
        let CanonicalObject::TableChunk { columns, rows, .. } = repo.get_object(digest)? else {
            return Err(LibraryError::Schema(format!(
                "backup chunk `{digest}` is not table data"
            )));
        };
        for col in &columns {
            if !ident_ok(col) {
                return Err(LibraryError::Schema(format!(
                    "restore refuses unsafe column `{name}.{col}`"
                )));
            }
        }
        if !ident_ok(name) {
            return Err(LibraryError::Schema(format!(
                "restore refuses unsafe table `{name}`"
            )));
        }
        let mut type_env = SqlTypeEnv::new();
        type_env.insert_table(
            table.parsed.table.clone(),
            table.parsed.columns.iter().cloned(),
        );
        for row in rows {
            let insert = insert_sql(name, &columns, row.len())?;
            exec_bound(conn, opts, &insert, row, type_env.clone()).await?;
        }
    }
    Ok(())
}

/// Decode the identity object for a unit, or reject a mismatched object kind.
fn load_identity(
    repo: &BackupRepository,
    unit: &BackupUnit,
) -> Result<BTreeMap<String, IdentityHighWater>> {
    match repo.get_object(&unit.identity_object)? {
        CanonicalObject::Identity { entries } => Ok(entries),
        _ => Err(LibraryError::Schema(
            "backup identity object is not Identity".into(),
        )),
    }
}

/// Drop indexes then tables owned by `schema` (optionally keeping `plugin_databases`).
async fn drop_owned_schema<C>(
    conn: &C,
    schema: &CanonicalDatabaseSchema,
    kind: CanonicalRestoreKind,
    extra_drop: &[String],
    preserve_registry: bool,
    adapter: Option<&bookclerk_plugin_abi::SharedAdapterBackupOps>,
) -> Result<()>
where
    C: ConnectionTrait,
{
    let mut names: Vec<String> = schema.table_names();
    if kind == CanonicalRestoreKind::Library {
        if let Ok(latest) = library_canonical_schema() {
            for n in latest.table_names() {
                if !names.iter().any(|e| e == &n) {
                    names.push(n);
                }
            }
        }
    }
    for extra in extra_drop {
        if !names.iter().any(|e| e == extra) {
            names.push(extra.clone());
        }
    }
    if kind == CanonicalRestoreKind::PluginBinding {
        for reserved in [SQL_CATALOG_TABLE, SQL_SCHEMA_TABLE, SQL_DDL_TABLE] {
            if !names.iter().any(|e| e == reserved) {
                names.push(reserved.to_string());
            }
        }
    }
    if !names.iter().any(|e| e == SQL_IDENTITY_TABLE) {
        names.push(SQL_IDENTITY_TABLE.to_string());
    }
    names.retain(|n| !(preserve_registry && is_registry_table(n)));
    for name in &names {
        if !ident_ok(name) {
            return Err(LibraryError::Schema(format!(
                "refusing to drop unsafe identifier `{name}` during backup restore"
            )));
        }
    }
    backup_drop_user_relations(conn, adapter, &names).await
}

/// Execute one admitted CREATE TABLE / CREATE INDEX statement plus companions.
async fn apply_canonical_ddl<C>(
    conn: &C,
    canonical: &str,
    kind: CanonicalRestoreKind,
    opts: &CanonicalRestoreOpts,
) -> Result<()>
where
    C: ConnectionTrait + StreamTrait,
{
    if !statement_is_admitted(canonical) {
        return Err(LibraryError::Schema(format!(
            "restore refuses SQL that is not admitted Bookclerk DDL: `{canonical}`"
        )));
    }
    crate::sql_plan::execute_sql_on(
        opts.in_process,
        conn,
        canonical,
        std::iter::empty::<sea_orm::Value>(),
        crate::migrations::host_sql_type_env(),
    )
    .await?;
    if kind == CanonicalRestoreKind::PluginBinding && opts.adapter.is_none() {
        // Only a connection without an adapter replays catalog companions:
        // it runs the DDL without them. An adapter writes them itself while
        // running the DDL, so replaying them there would insert the catalog
        // rows twice.
        // SeaQuery catalog DML uses quoted identifiers that typed typecheck
        // rejects. Host-canonical transport skips typecheck; the CREATE/INDEX
        // itself still lowers through `execute_sql_on` so AUTOINCREMENT works.
        for companion in bookclerk_plugin_abi::catalog_companions(canonical) {
            bookclerk_db_exec::execute_canonical(
                conn,
                &companion,
                std::iter::empty::<sea_orm::Value>(),
            )
            .await
            .map_err(LibraryError::from_db_err)?;
        }
    }
    Ok(())
}

/// Restore identity high-water values using adapter catalogs.
async fn restore_identity<C>(
    conn: &C,
    identity: &BTreeMap<String, IdentityHighWater>,
    opts: &CanonicalRestoreOpts,
) -> Result<()>
where
    C: ConnectionTrait,
{
    let n = identity.len();
    if n > MAX_CANONICAL_SCHEMA_TABLES {
        return Err(LibraryError::Schema(format!(
            "identity catalog has {n} entries; maximum is {MAX_CANONICAL_SCHEMA_TABLES}"
        )));
    }
    let mut rows = Vec::with_capacity(n);
    for (table, hw) in identity {
        if !ident_ok(table) || !ident_ok(&hw.column) {
            return Err(LibraryError::Schema(format!(
                "unsafe identity identifier `{table}.{}`",
                hw.column
            )));
        }
        rows.push(DbIdentityHighWater {
            table: table.clone(),
            last: hw.last,
        });
    }
    backup_import_identity(conn, opts.adapter.as_ref(), &rows).await
}

/// Build a single-row INSERT with positional `?` placeholders.
fn insert_sql(table: &str, columns: &[String], n: usize) -> Result<String> {
    if n != columns.len() {
        return Err(LibraryError::Schema(format!(
            "restore row for `{table}` has {n} cells; expected {}",
            columns.len()
        )));
    }
    if n == 0 {
        return Err(LibraryError::Schema(format!(
            "restore refuses empty INSERT into `{table}`"
        )));
    }
    let placeholders = vec!["?"; n].join(", ");
    Ok(format!(
        "INSERT INTO {table} ({}) VALUES ({placeholders})",
        columns.join(", ")
    ))
}

/// True when `name` is the library plugin-database registry table.
fn is_registry_table(name: &str) -> bool {
    LIBRARY_SKIP_TABLES
        .iter()
        .any(|t| t.eq_ignore_ascii_case(name))
}

/// True when the binding has any non-engine user table (catalog missing + tables
/// means restore would merge).
async fn binding_has_user_tables(
    db: &DatabaseConnection,
    adapter: Option<&bookclerk_plugin_abi::SharedAdapterBackupOps>,
) -> Result<bool> {
    let names = backup_list_user_relations(db, adapter).await?;
    Ok(!names.is_empty())
}

/// Applies admitted canonical DDL plus binding companions (tests / bootstrap).
///
/// # Errors
///
/// Returns when a statement fails.
pub async fn apply_admitted_sql(
    db: &DatabaseConnection,
    statements: &[&str],
    kind: CanonicalRestoreKind,
) -> Result<()> {
    for sql in statements {
        apply_canonical_ddl(db, sql, kind, &CanonicalRestoreOpts::default()).await?;
    }
    Ok(())
}

/// True when `sql` is admitted `CREATE TABLE` or `CREATE INDEX` (tests).
#[must_use]
pub fn statement_is_admitted(sql: &str) -> bool {
    parse_create_table_schema(sql).is_some() || parse_create_index_sql(sql).is_some()
}
