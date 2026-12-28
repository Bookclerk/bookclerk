//! `bookclerk import` — native backup and Libation Files import.

use std::path::PathBuf;

use bookclerk_config::Config;
use bookclerk_migrate::{import_native, migrate, MigrateOptions, NativeImportOptions};
use clap::Subcommand;

use crate::format_out::{emit, err_line, line, OutputFormat};

#[derive(Debug, Subcommand)]
/// `bookclerk import` subcommands: native `.tar.gz` restore or classic Libation Files.
pub enum ImportCommand {
    /// Restore a native Bookclerk `.tar.gz` backup into the files directory.
    ///
    /// Stop `bookclerkd` first. An archive that holds anything `export
    /// native` doesn't write, such as a key file or a link, is refused
    /// before a file changes.
    Native {
        /// Archive path.
        #[arg(long = "from", value_name = "ARCHIVE")]
        from: PathBuf,
        /// Overwrite existing files.
        #[arg(long)]
        force: bool,
        /// Report only; do not write.
        #[arg(long)]
        dry_run: bool,
    },
    /// Import classic Libation Files (Settings / accounts / DB).
    Libation {
        /// Classic Libation Files directory (or `BOOKCLERK_CLASSIC_FILES`).
        #[arg(long = "from", env = "BOOKCLERK_CLASSIC_FILES")]
        from: PathBuf,
        /// Overwrite existing `config.toml`.
        #[arg(long)]
        force: bool,
        /// No-op retained for compatibility (credentials are never imported by migrate).
        #[arg(long)]
        skip_auth: bool,
        /// Print what would be imported without writing.
        #[arg(long)]
        dry_run: bool,
    },
}

/// Runs native or Libation import and prints a summary (or JSON via `--format`).
pub async fn run(
    command: ImportCommand,
    config: &Config,
    format: OutputFormat,
) -> anyhow::Result<()> {
    match command {
        ImportCommand::Native {
            from,
            force,
            dry_run,
        } => {
            let dest = config.paths().files_dir.clone();
            let summary = import_native(NativeImportOptions {
                archive: from,
                dest_files_dir: dest.clone(),
                force,
                dry_run,
            })?;
            emit(format, &summary, || {
                line(format!("dest\t{}", dest.display()));
                line(format!("files\t{}", summary.files));
                line(format!("format_version\t{}", summary.format_version));
                for w in &summary.warnings {
                    err_line(format!("warning: {w}"));
                }
                if dry_run {
                    err_line("dry-run: no files written");
                }
            })
        }
        ImportCommand::Libation {
            from,
            force,
            skip_auth,
            dry_run,
        } => {
            let dest = config.paths().files_dir.clone();
            err_line(format!(
                "importing libation from {} → {}",
                from.display(),
                dest.display()
            ));
            // Imported accounts and books belong to the Audible plugin, so it
            // has to be installed before a Libation library can be imported.
            let plugins = bookclerk_plugin_host::discover_plugins(config)?;
            let audible =
                bookclerk_plugin_host::resolve_plugin_ref(&plugins, "audible").map_err(|err| {
                    anyhow::anyhow!(
                        "install the Audible plugin before importing a Libation library: {err}"
                    )
                })?;
            let local_plugin_key = bookclerk_plugin_host::resolve_plugin_ref(&plugins, "local")
                .ok()
                .map(|local| local.plugin_key().canonical().to_string());
            let summary = migrate(MigrateOptions {
                source: from,
                dest_files_dir: dest,
                force,
                skip_auth,
                dry_run,
                audible_plugin_key: audible.plugin_key().canonical().to_string(),
                local_plugin_key,
                host_config: Some(config.clone()),
            })
            .await?;
            emit(format, &summary, || {
                line(format!("settings\t{}", summary.settings_imported));
                line(format!("accounts\t{}", summary.accounts));
                line(format!("credentials\t{}", summary.credentials));
                line(format!("books\t{}", summary.books));
                line(format!("acquired\t{}", summary.acquired));
                line(format!("storage_keys\t{}", summary.storage_keys));
                for warning in &summary.warnings {
                    err_line(format!("warning: {warning}"));
                }
                if dry_run {
                    err_line("dry-run: no files written");
                }
            })
        }
    }
}
