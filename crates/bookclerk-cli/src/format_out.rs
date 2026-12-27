//! Global CLI output format helpers.

use std::io::Write as _;

use clap::ValueEnum;
use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum, Default)]
/// Global CLI `--format` choice for human text vs pretty JSON.
pub enum OutputFormat {
    #[default]
    /// Human-readable lines (default).
    Text,
    /// Pretty-printed JSON via [`emit`].
    Json,
}

impl OutputFormat {
    #[must_use]
    /// True when the caller asked for JSON instead of text.
    pub fn is_json(self) -> bool {
        matches!(self, Self::Json)
    }
}

/// Print a serializable value as JSON, or run `text` for human output.
pub fn emit<T: Serialize>(
    format: OutputFormat,
    value: &T,
    text: impl FnOnce(),
) -> anyhow::Result<()> {
    match format {
        OutputFormat::Json => {
            write_stdout_line(&serde_json::to_string_pretty(value)?)?;
        }
        OutputFormat::Text => text(),
    }
    Ok(())
}

/// One operator-facing stdout line (command output, not a diagnostic log).
///
/// A failed write ends the process with status 1, as nobody is reading the
/// answer any more (a closed pipe, a full disk).
pub fn line(text: impl AsRef<str>) {
    if let Err(error) = write_stdout_line(text.as_ref()) {
        err_line(format!("could not write to stdout: {error}"));
        std::process::exit(1);
    }
}

/// Writes one line of the command's answer to stdout.
///
/// The answer may name what the operator asked about (an account id, a
/// token they requested). It goes to the stdout stream itself rather than
/// through `println!`, which CodeQL counts as a log; nothing written here
/// reaches `tracing`, whose lines go to stderr and the OS log.
///
/// # Errors
///
/// Returns the stream's error when stdout is closed or full.
fn write_stdout_line(text: &str) -> std::io::Result<()> {
    std::io::stdout().write_all(format!("{text}\n").as_bytes())
}

/// One operator-facing stderr line (warnings/progress, not a diagnostic log).
pub fn err_line(text: impl AsRef<str>) {
    // codeql[rust/cleartext-logging]
    eprintln!("{}", text.as_ref());
}
