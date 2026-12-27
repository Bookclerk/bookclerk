//! Secrets leave the environment and stay available to the program.
//!
//! The one test runs in a process of its own (this target holds no other),
//! so changing the environment disturbs nothing else.

// Test code: unwrap/expect are fine here.
#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::ffi::OsStr;
use std::process::Command;

use bookclerk_config::{hand_secrets_to_restart, secret_var, take_environment_secrets};

/// A secret the operator gives one plugin.
const SECRET: &str = "BOOKCLERK_PLUGIN_S3__AWS_SECRET_ACCESS_KEY";
/// A variable that holds no secret.
const PLAIN: &str = "BOOKCLERK_FILES_DIR";

#[test]
fn a_taken_secret_stays_available_but_is_not_inherited() {
    std::env::set_var(SECRET, "first-value");
    std::env::set_var(PLAIN, "/library");
    assert_eq!(secret_var(SECRET).as_deref(), Some("first-value"));

    take_environment_secrets();

    assert_eq!(std::env::var_os(SECRET), None);
    assert_eq!(secret_var(SECRET).as_deref(), Some("first-value"));
    assert_eq!(std::env::var(PLAIN).as_deref(), Ok("/library"));

    let mut restart = Command::new("this-program");
    hand_secrets_to_restart(&mut restart);
    let handed: Vec<_> = restart.get_envs().collect();
    assert!(handed.contains(&(OsStr::new(SECRET), Some(OsStr::new("first-value")))));

    // Set again, it replaces what was taken.
    std::env::set_var(SECRET, "second-value");
    assert_eq!(secret_var(SECRET).as_deref(), Some("second-value"));
    take_environment_secrets();
    assert_eq!(std::env::var_os(SECRET), None);
    assert_eq!(secret_var(SECRET).as_deref(), Some("second-value"));
}
