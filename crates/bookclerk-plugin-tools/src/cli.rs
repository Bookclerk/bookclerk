//! CLI entry for the `bookclerk-plugin` binary.
//!
//! Audience: humans and CI invoking authoring subcommands.

#![allow(clippy::missing_docs_in_private_items)]

use std::env;
use std::path::PathBuf;
use std::process::ExitCode;

use bookclerk_plugin_manifest::{format_manifest, parse};

use crate::{
    check_plugin, license_files, package_plugin, smoke_plugin, sync_embed, test_plugin,
    TEST_DATABASE_PROFILES,
};

/// Runs the authoring CLI (`check` / `fmt` / `sync-embed` / `package` / `smoke` / `test`).
///
/// Reads `std::env::args` after the binary name. Unknown commands or missing
/// required flags print usage to stderr and return exit code `2`.
///
/// # Returns
///
/// Process [`ExitCode`]: `0` on success, `1` on command failure, `2` on usage
/// errors.
///
/// # Examples
///
/// ```ignore
/// // from src/bin/bookclerk-plugin.rs
/// fn main() -> std::process::ExitCode {
///     bookclerk_plugin_tools::run_tools_cli()
/// }
/// ```
pub fn run() -> ExitCode {
    let mut args = env::args().skip(1).collect::<Vec<_>>();
    // `cargo plugin -- check .` forwards a literal `--` because the alias
    // already ends with one.
    if args.first().map(String::as_str) == Some("--") {
        args.remove(0);
    }
    if args.is_empty() {
        eprint_usage();
        return ExitCode::from(2);
    }
    let cmd = args.remove(0);
    match cmd.as_str() {
        "check" => cmd_check(&args),
        "fmt" => cmd_fmt(&args),
        "sync-embed" => cmd_sync_embed(&args),
        "package" => cmd_package(&args),
        "smoke" => cmd_smoke(&args),
        "test" => cmd_test(&args),
        "-h" | "--help" | "help" => {
            eprint_usage();
            ExitCode::SUCCESS
        }
        other => {
            eprintln!("unknown command: {other}");
            eprint_usage();
            ExitCode::from(2)
        }
    }
}

fn eprint_usage() {
    eprintln!(
        "\
bookclerk-plugin — Bookclerk plugin authoring helpers

Usage:
  bookclerk-plugin check [dir]
  bookclerk-plugin fmt [--check] [plugin.toml]
  bookclerk-plugin sync-embed [dir]
  bookclerk-plugin package --out <dir> [plugin-dir]
  bookclerk-plugin smoke [dir]
  bookclerk-plugin test [dir] [--profile <first-party|minimum>]... [-- <runner args>]
"
    );
}

fn cmd_check(args: &[String]) -> ExitCode {
    let dir = PathBuf::from(args.first().map(String::as_str).unwrap_or("."));
    match check_plugin(&dir) {
        Ok(msg) => {
            println!("{msg}");
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("check failed: {err}");
            ExitCode::FAILURE
        }
    }
}

fn cmd_sync_embed(args: &[String]) -> ExitCode {
    let dir = PathBuf::from(args.first().map(String::as_str).unwrap_or("."));
    match sync_embed(&dir) {
        Ok(msg) => {
            println!("{msg}");
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("sync-embed failed: {err}");
            ExitCode::FAILURE
        }
    }
}

fn cmd_smoke(args: &[String]) -> ExitCode {
    let dir = PathBuf::from(args.first().map(String::as_str).unwrap_or("."));
    match smoke_plugin(&dir) {
        Ok(msg) => {
            println!("{msg}");
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("smoke failed: {err}");
            ExitCode::FAILURE
        }
    }
}

fn cmd_test(args: &[String]) -> ExitCode {
    let mut dir = PathBuf::from(".");
    let mut profiles = Vec::new();
    let mut runner_args = Vec::new();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--" => {
                runner_args.extend(args[i + 1..].iter().cloned());
                break;
            }
            "--profile" => {
                i += 1;
                if i >= args.len() {
                    eprintln!("--profile requires a name");
                    return ExitCode::from(2);
                }
                profiles.push(args[i].clone());
            }
            a if !a.starts_with('-') => dir = PathBuf::from(a),
            a => {
                eprintln!("unknown test flag: {a}");
                return ExitCode::from(2);
            }
        }
        i += 1;
    }
    if profiles.is_empty() {
        profiles = TEST_DATABASE_PROFILES
            .iter()
            .map(|p| (*p).to_string())
            .collect();
    }
    match test_plugin(&dir, &profiles, &runner_args) {
        Ok(msg) => {
            println!("{msg}");
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("test failed: {err}");
            ExitCode::FAILURE
        }
    }
}

fn cmd_fmt(args: &[String]) -> ExitCode {
    let mut check_only = false;
    let mut path = PathBuf::from("plugin.toml");
    for a in args {
        if a == "--check" {
            check_only = true;
        } else if !a.starts_with('-') {
            path = PathBuf::from(a);
        } else {
            eprintln!("unknown fmt flag: {a}");
            return ExitCode::from(2);
        }
    }
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(err) => {
            eprintln!("read {}: {err}", path.display());
            return ExitCode::FAILURE;
        }
    };
    let formatted = match parse(&text).and_then(|m| format_manifest(&m)) {
        Ok(s) => s,
        Err(err) => {
            eprintln!("fmt failed: {err}");
            return ExitCode::FAILURE;
        }
    };
    if check_only {
        if text == formatted || normalize_nl(&text) == normalize_nl(&formatted) {
            println!("ok {}", path.display());
            ExitCode::SUCCESS
        } else {
            eprintln!("would reformat {}", path.display());
            ExitCode::FAILURE
        }
    } else {
        match std::fs::write(&path, &formatted) {
            Ok(()) => {
                println!("wrote {}", path.display());
                ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!("write {}: {err}", path.display());
                ExitCode::FAILURE
            }
        }
    }
}

fn normalize_nl(s: &str) -> String {
    let mut t = s.replace("\r\n", "\n");
    if !t.ends_with('\n') {
        t.push('\n');
    }
    t
}

fn cmd_package(args: &[String]) -> ExitCode {
    let mut out = None;
    let mut dir = PathBuf::from(".");
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--out" => {
                i += 1;
                if i >= args.len() {
                    eprintln!("--out requires a directory");
                    return ExitCode::from(2);
                }
                out = Some(PathBuf::from(&args[i]));
            }
            a if !a.starts_with('-') => dir = PathBuf::from(a),
            a => {
                eprintln!("unknown package flag: {a}");
                return ExitCode::from(2);
            }
        }
        i += 1;
    }
    let Some(out) = out else {
        eprintln!("package requires --out <dir>");
        return ExitCode::from(2);
    };
    match package_plugin(&dir, &out) {
        Ok(path) => {
            println!("packed {}", path.display());
            if license_files(&dir).is_ok_and(|names| names.is_empty()) {
                eprintln!(
                    "note: the plugin has no LICENSE file; add one, and \
                     THIRD-PARTY-NOTICES.txt when it bundles other software, \
                     before you publish the archive"
                );
            }
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("package failed: {err}");
            ExitCode::FAILURE
        }
    }
}
