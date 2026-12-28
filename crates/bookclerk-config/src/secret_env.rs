//! Secrets given to a Bookclerk program in environment variables.
//!
//! The environment a program starts with stays in its memory where the
//! system put it, and the system shows that memory to other processes of the
//! same user: `/proc/<pid>/environ` on Linux, the process list on macOS.
//! There, no sandbox rule stops a jailed plugin from asking. Removing a
//! variable only drops the pointer to it.
//!
//! So each host program calls [`take_environment_secrets`] first thing in
//! `main`. It moves every variable [`is_secret_variable`] names into this
//! module, overwrites the original bytes and removes the variable, so no
//! child process inherits it either. Code that needs such a value asks
//! [`secret_var`] (or [`secret_var_os`]) and never `std::env::var`.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::process::Command;
use std::sync::{Mutex, MutexGuard, PoisonError};

/// Prefix shared by the host's own `BOOKCLERK_PLUGIN_*` settings and the
/// values an operator gives one plugin.
const PLUGIN_PREFIX: &str = "BOOKCLERK_PLUGIN_";

/// Prefix of a sign-in provider's variables.
const OIDC_PREFIX: &str = "BOOKCLERK_OIDC_";

/// Variables that hold a secret under a fixed name. Some are not
/// Bookclerk's: an operator's shell often carries them, and Bookclerk reads
/// them only to keep their values out of its logs.
const SECRET_NAMES: [&str; 12] = [
    crate::AUTH_PASSWORD_ENV,
    "BOOKCLERK_OPERATOR_TOKEN",
    "BOOKCLERK_DATABASE_POSTGRES_URL",
    "BOOKCLERK_AWS_ACCESS_KEY_ID",
    "BOOKCLERK_AWS_SECRET_ACCESS_KEY",
    "BOOKCLERK_AWS_SESSION_TOKEN",
    "BOOKCLERK_DIAGNOSTICS_GITHUB_TOKEN",
    "AWS_ACCESS_KEY_ID",
    "AWS_SECRET_ACCESS_KEY",
    "AWS_SESSION_TOKEN",
    "GITHUB_TOKEN",
    "CLOUDFLARE_API_TOKEN",
];

/// The secrets taken from the environment, by variable name.
static TAKEN: Mutex<BTreeMap<String, OsString>> = Mutex::new(BTreeMap::new());

/// The taken secrets. No code panics while holding the lock, so a poisoned
/// one still guards a whole map.
fn taken() -> MutexGuard<'static, BTreeMap<String, OsString>> {
    TAKEN.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether environment variable `name` holds a secret.
///
/// Every value an operator gives a plugin counts, because only the plugin
/// knows which of its names is a key. Those are `BOOKCLERK_PLUGIN_<ID>__<NAME>`;
/// the host's own `BOOKCLERK_PLUGIN_*` settings never hold a double
/// underscore.
#[must_use]
pub fn is_secret_variable(name: &str) -> bool {
    if SECRET_NAMES.contains(&name) {
        return true;
    }
    if let Some(rest) = name.strip_prefix(OIDC_PREFIX) {
        return rest.ends_with("_CLIENT_SECRET") || rest.ends_with("_APPLE_PRIVATE_KEY");
    }
    name.strip_prefix(PLUGIN_PREFIX)
        .is_some_and(|rest| rest.contains("__"))
}

/// `name` as this module stores it: Windows ignores case in variable names.
fn stored_name(name: &str) -> String {
    if cfg!(windows) {
        name.to_ascii_uppercase()
    } else {
        name.to_owned()
    }
}

/// Moves the secrets out of this process's environment.
///
/// Afterwards [`secret_var`] still returns them, but neither the environment
/// block other processes can read nor a child process holds them. Call it as
/// the first statement of `main`, before anything starts a thread: it writes
/// to the environment, which another thread could be reading.
///
/// A second call takes what was set since the first.
pub fn take_environment_secrets() {
    let secrets: Vec<(OsString, OsString)> = std::env::vars_os()
        .filter(|(name, _)| {
            name.to_str()
                .is_some_and(|name| is_secret_variable(&stored_name(name)))
        })
        .collect();
    // All of them before the first is removed: on Windows that moves the
    // variables behind it, which would leave a copy where they were.
    for (name, value) in &secrets {
        overwrite(name, value);
    }
    let mut found: BTreeMap<String, OsString> = BTreeMap::new();
    for (name, value) in secrets {
        std::env::remove_var(&name);
        if let Some(name) = name.to_str() {
            // `getenv` finds the first of two variables with one name.
            found.entry(stored_name(name)).or_insert(value);
        }
    }
    taken().extend(found);
}

/// Overwrites every value of variable `name` where the environment holds it.
///
/// # Arguments
///
/// * `name` - The variable's name.
/// * `_value` - Its value, which only Windows needs.
#[cfg(unix)]
#[allow(unsafe_code)] // The environment block has no safe mutable view.
fn overwrite(name: &OsStr, _value: &OsStr) {
    use std::ffi::{c_char, CStr};
    use std::os::unix::ffi::OsStrExt as _;

    #[cfg(target_os = "macos")]
    extern "C" {
        /// Where libSystem keeps `environ`, which a library can't name.
        fn _NSGetEnviron() -> *mut *mut *mut c_char;
    }
    #[cfg(not(target_os = "macos"))]
    extern "C" {
        /// The environment: pointers to `NAME=value`, ended by a null one.
        static environ: *mut *mut c_char;
    }

    // SAFETY: both name the C library's environment pointer, which is set
    // before `main`.
    #[cfg(target_os = "macos")]
    let mut entry = unsafe { *_NSGetEnviron() };
    #[cfg(not(target_os = "macos"))]
    let mut entry = unsafe { environ };
    if entry.is_null() {
        return;
    }
    // SAFETY: the caller runs before any other thread, so the array and its
    // strings don't change underneath. The array ends with a null pointer and
    // each string with a NUL. The strings are writable: POSIX lets a program
    // change them, and only the bytes between `=` and the NUL are written, so
    // each stays a string of the same variable.
    unsafe {
        while !(*entry).is_null() {
            let text = *entry;
            let bytes = CStr::from_ptr(text).to_bytes();
            let len = bytes.len();
            let value_at = bytes
                .strip_prefix(name.as_bytes())
                .filter(|rest| rest.first() == Some(&b'='))
                .map(|rest| len - rest.len() + 1);
            if let Some(start) = value_at {
                for offset in start..len {
                    // Volatile, so the compiler keeps a write nothing reads.
                    text.add(offset).write_volatile(0);
                }
            }
            entry = entry.add(1);
        }
    }
}

/// Overwrites the value of variable `name` where the environment holds it.
///
/// Windows changes a value of the same length in place.
///
/// # Arguments
///
/// * `name` - The variable's name.
/// * `value` - Its value.
#[cfg(windows)]
fn overwrite(name: &OsStr, value: &OsStr) {
    use std::os::windows::ffi::OsStrExt as _;

    std::env::set_var(name, "x".repeat(value.encode_wide().count()));
}

/// The value of secret variable `name`, from the environment or as
/// [`take_environment_secrets`] took it.
#[must_use]
pub fn secret_var_os(name: &str) -> Option<OsString> {
    std::env::var_os(name).or_else(|| taken().get(&stored_name(name)).cloned())
}

/// [`secret_var_os`] as text; `None` too for a value that isn't UTF-8.
#[must_use]
pub fn secret_var(name: &str) -> Option<String> {
    secret_var_os(name)?.into_string().ok()
}

/// Gives the taken secrets to `command`, which starts this same program
/// again.
///
/// Its new process takes them from its environment in turn. No other child
/// may be given them.
pub fn hand_secrets_to_restart(command: &mut Command) {
    for (name, value) in taken().iter() {
        command.env(name, value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_secrets_are_taken() {
        for name in [
            "BOOKCLERK_AUTH_PASSWORD",
            "BOOKCLERK_OPERATOR_TOKEN",
            "BOOKCLERK_DATABASE_POSTGRES_URL",
            "BOOKCLERK_OIDC_MY_IDP_CLIENT_SECRET",
            "BOOKCLERK_OIDC_APPLE_APPLE_PRIVATE_KEY",
            "BOOKCLERK_PLUGIN_S3__AWS_SECRET_ACCESS_KEY",
            "BOOKCLERK_PLUGIN_S3__AWS_REGION",
            "GITHUB_TOKEN",
        ] {
            assert!(is_secret_variable(name), "{name}");
        }
        for name in [
            "PATH",
            "HOME",
            "BOOKCLERK_FILES_DIR",
            "BOOKCLERK_AUTH_PASSWORD_FILE",
            "BOOKCLERK_DATABASE_POSTGRES_URL_FILE",
            "BOOKCLERK_PLUGIN_DIRS",
            "BOOKCLERK_PLUGIN_JAIL",
            "BOOKCLERK_PLUGIN_ISOLATION",
        ] {
            assert!(!is_secret_variable(name), "{name}");
        }
    }

    /// The names other modules build must be ones this module takes.
    #[test]
    fn provider_variables_are_secrets() {
        assert!(is_secret_variable(&crate::oidc_client_secret_env_key(
            "my-idp"
        )));
        assert!(is_secret_variable(&crate::oidc_apple_private_key_env_key(
            "apple"
        )));
    }
}
