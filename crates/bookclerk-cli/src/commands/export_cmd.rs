//! `bookclerk export` — native backup, Libation, library spreadsheet, Postgres.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use bookclerk_config::Config;
use bookclerk_migrate::{
    export_libation, export_native, write_classic_storefront_file, LibationExportOptions,
    LibationExportSummary, NativeExportOptions, NativeLibrary,
};
use clap::Subcommand;

use crate::commands::copydb::{self, CopyDbArgs, CopyDbFormat};
use crate::commands::db;
use crate::commands::export::{load_rows, write_export};
use crate::format_out::{emit, err_line, line, OutputFormat};

#[derive(Debug, Subcommand)]
/// `bookclerk export` subcommands: native backup, Libation, spreadsheet, or Postgres copy.
pub enum ExportCommand {
    /// Write a portable Bookclerk `.tar.gz` backup of the files directory.
    ///
    /// The archive holds what `config.toml` and the library hold, passwords
    /// included, so only you can read it. The library is copied as of one
    /// moment; a running `bookclerkd` may go on writing.
    Native {
        /// Destination archive path.
        #[arg(short, long)]
        path: PathBuf,
        /// Include `plugins/**/plugin.toml` (not binaries).
        #[arg(long)]
        include_plugin_manifests: bool,
        /// Include `cache/` (large).
        #[arg(long)]
        include_cache: bool,
        /// Include `logs/`.
        #[arg(long)]
        include_logs: bool,
        /// Include `plugin-databases/` (SQLite binding files). Stop
        /// `bookclerkd` first: the export fails if one changes meanwhile.
        #[arg(long)]
        include_plugin_databases: bool,
    },
    /// Export Settings.json, AccountsSettings.json, and LibationContext.db.
    Libation {
        /// Destination classic Libation Files directory.
        #[arg(short, long)]
        path: PathBuf,
        /// Overwrite an existing destination directory.
        #[arg(long)]
        force: bool,
        /// Report only; do not write.
        #[arg(long)]
        dry_run: bool,
        /// Write this person's tags, ratings and finished flags (login name
        /// or user id); without it they are empty.
        #[arg(long)]
        user: Option<String>,
    },
    /// Export library titles as CSV / JSON / XLSX: the whole library, or
    /// with `--user` that person's view with their tags and finished flags.
    Library {
        /// Output file path.
        #[arg(short, long)]
        path: PathBuf,
        #[arg(long)]
        /// Force CSV even when the destination extension is not `.csv`.
        csv: bool,
        #[arg(long)]
        /// Force JSON even when the destination extension is not `.json`.
        json: bool,
        #[arg(long)]
        /// Force XLSX even when the destination extension is not `.xlsx`.
        xlsx: bool,
        /// Limit to specific ASINs / title ids.
        asins: Vec<String>,
        #[arg(long)]
        /// Limit exported library rows to this account id when set.
        account: Option<String>,
        #[arg(long)]
        /// Fill `tags` and `is_finished` with this person's own state (login
        /// name or user id); without it they are empty.
        user: Option<String>,
    },
    /// Copy library.db to PostgreSQL.
    Postgres {
        #[command(flatten)]
        /// Flattened `copydb` flags for the Postgres export path.
        args: CopyDbArgs,
    },
}

/// How long a stopped export to a pipe or a device gets to end by itself.
const PIPE_STOP_WAIT: Duration = Duration::from_secs(2);

/// The exit code of a command that Ctrl-C ended, as shells report it.
const INTERRUPTED: i32 = 130;

/// Runs `work` until it is done or Ctrl-C is pressed. Dropping it then, rather
/// than dying, removes the copies of the library it made.
///
/// # Errors
///
/// Returns an error when Ctrl-C was pressed.
async fn or_interrupted<F: Future>(work: F) -> anyhow::Result<F::Output> {
    tokio::select! {
        done = work => Ok(done),
        Ok(()) = tokio::signal::ctrl_c() => anyhow::bail!("the export was stopped"),
    }
}

/// Whether `path` names what this command's stdout goes to, as `/dev/stdout`
/// does.
#[cfg(unix)]
fn is_stdout(path: &Path) -> bool {
    use std::os::fd::AsFd as _;
    use std::os::unix::fs::MetadataExt as _;
    // On macOS the names in `/dev/fd` have an identity of their own, not that
    // of the open file.
    let names = ["/dev/stdout", "/dev/fd/1"].map(Path::new);
    if names.contains(&path)
        || std::fs::canonicalize(path).is_ok_and(|found| names.contains(&found.as_path()))
    {
        return true;
    }
    let stdout = std::io::stdout()
        .as_fd()
        .try_clone_to_owned()
        .and_then(|stdout| std::fs::File::from(stdout).metadata());
    match (stdout, std::fs::metadata(path)) {
        (Ok(stdout), Ok(named)) => (stdout.dev(), stdout.ino()) == (named.dev(), named.ino()),
        _ => false,
    }
}

/// Windows has no path that names it.
#[cfg(not(unix))]
fn is_stdout(_path: &Path) -> bool {
    false
}

/// Dispatches an export subcommand and prints a human or JSON summary.
pub async fn run(
    command: ExportCommand,
    config: &Config,
    format: OutputFormat,
) -> anyhow::Result<()> {
    match command {
        ExportCommand::Native {
            path,
            include_plugin_manifests,
            include_cache,
            include_logs,
            include_plugin_databases,
        } => {
            let files_dir = config.paths().files_dir.clone();
            let live = db::library_is_in_files_dir(config);
            let snapshot = if live && files_dir.join("library.db").exists() {
                or_interrupted(db::snapshot_sqlite_library(config)).await??
            } else {
                None
            };
            let library = match (&snapshot, live) {
                (Some(snapshot), _) => NativeLibrary::Copy(snapshot.database.clone()),
                (None, true) => NativeLibrary::Empty,
                (None, false) => NativeLibrary::Elsewhere,
            };
            // Asked now: a file at `path` is another one after the export.
            let is_stdout = is_stdout(&path);
            let to_pipe = std::fs::metadata(&path).is_ok_and(|found| !found.is_file());
            let stop = Arc::new(AtomicBool::new(false));
            let options = NativeExportOptions {
                files_dir,
                library,
                dest: path,
                bookclerk_version: env!("CARGO_PKG_VERSION").into(),
                include_plugin_manifests,
                include_cache,
                include_logs,
                include_plugin_databases,
                stop: Arc::clone(&stop),
            };
            let mut export = bookclerk_config::task::spawn_blocking(move || export_native(options));
            let summary = if let Ok(finished) = or_interrupted(&mut export).await {
                finished??
            } else {
                stop.store(true, Ordering::Relaxed);
                if to_pipe {
                    // Opening or writing a pipe nobody reads never returns,
                    // and holds nothing this has to remove.
                    if let Ok(finished) = tokio::time::timeout(PIPE_STOP_WAIT, &mut export).await {
                        finished??
                    } else {
                        drop(snapshot);
                        err_line("error: the export was stopped");
                        std::process::exit(INTERRUPTED);
                    }
                } else {
                    // Wait for it to stop, so it removes what it wrote. It
                    // may have been done already, which is no failure.
                    export.await??
                }
            };
            // The archive is all that may go to stdout when it goes there.
            let say = |text: String| {
                if is_stdout {
                    err_line(text);
                } else {
                    line(text);
                }
            };
            if is_stdout && matches!(format, OutputFormat::Json) {
                say(serde_json::to_string_pretty(&summary)?);
                return Ok(());
            }
            emit(format, &summary, || {
                say(format!(
                    "exported {} file(s) → {}",
                    summary.files, summary.archive
                ));
                for item in &summary.included {
                    say(format!("  {item}"));
                }
                for warning in &summary.warnings {
                    err_line(format!("warning: {warning}"));
                }
            })
        }
        ExportCommand::Libation {
            path,
            force,
            dry_run,
            user,
        } => {
            let summary = export_libation(LibationExportOptions {
                files_dir: config.paths().files_dir.clone(),
                dest: path.clone(),
                force,
                dry_run,
                user,
            })
            .await?;
            if !dry_run {
                write_classic_storefront_file(&config.paths().files_dir, &path).await?;
            }
            emit_libation_export(format, &path, &summary, dry_run)
        }
        ExportCommand::Library {
            path,
            csv,
            json,
            xlsx,
            asins,
            account,
            user,
        } => {
            let store = crate::registry::open_library(config).await?;
            let user = match user {
                Some(user) => Some(crate::commands::nodes::resolve_user(&store, &user).await?),
                None => None,
            };
            let rows = load_rows(&store, account.as_deref(), &asins, user.as_ref()).await?;
            write_export(&path, &rows, csv, json, xlsx)?;
            let payload = serde_json::json!({
                "path": path.display().to_string(),
                "books": rows.len(),
            });
            emit(format, &payload, || {
                println!("exported {} book(s) to {}", rows.len(), path.display());
            })
        }
        ExportCommand::Postgres { args } => copydb::run(args, config).await,
    }
}

/// Prints a Libation export summary without reading identity rows.
fn emit_libation_export(
    format: OutputFormat,
    dest: &Path,
    summary: &LibationExportSummary,
    dry_run: bool,
) -> anyhow::Result<()> {
    let n_storefronts = summary.storefronts;
    let n_books = summary.books;
    let notes = summary.warnings.clone();
    emit(format, summary, || {
        line(format!("dest\t{}", dest.display()));
        line(format!("settings\t{}", summary.settings));
        line(format!("accounts\t{n_storefronts}"));
        line(format!("books\t{n_books}"));
        for note in &notes {
            eprintln!("warning: {note}");
        }
        if dry_run {
            eprintln!("dry-run: no files written");
        }
    })
}

/// Default postgres format for the redesigned CLI (native flat schema).
#[allow(dead_code)]
pub fn default_postgres_format() -> CopyDbFormat {
    CopyDbFormat::Flat
}
