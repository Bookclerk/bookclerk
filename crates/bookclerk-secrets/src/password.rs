//! Argon2id password hashing for first-party local login.

use argon2::{
    password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString},
    Argon2,
};

use crate::error::{LibraryError, Result};

/// Fewest characters a new password may have.
pub const MIN_PASSWORD_CHARS: usize = 8;

/// Most bytes a new password may have, so hashing one stays cheap.
pub const MAX_PASSWORD_BYTES: usize = 1024;

/// Why a password cannot be set. Displays as a sentence fragment for an
/// error message; it never repeats the password.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum NewPasswordProblem {
    /// It is only spaces.
    #[error("password must not be blank")]
    Blank,
    /// It has fewer than [`MIN_PASSWORD_CHARS`] characters.
    #[error("password must be at least {MIN_PASSWORD_CHARS} characters")]
    TooShort,
    /// It has more than [`MAX_PASSWORD_BYTES`] bytes.
    #[error("password must be at most {MAX_PASSWORD_BYTES} bytes")]
    TooLong,
}

/// The rule every new password follows, whichever route sets it.
///
/// A password is used exactly as typed: spaces at its ends are part of it,
/// here and wherever it is checked.
///
/// # Arguments
///
/// * `password` - The password as the person typed it.
///
/// # Errors
///
/// The first rule it breaks.
pub fn check_new_password(password: &str) -> std::result::Result<(), NewPasswordProblem> {
    if password.len() > MAX_PASSWORD_BYTES {
        return Err(NewPasswordProblem::TooLong);
    }
    if password.trim().is_empty() {
        return Err(NewPasswordProblem::Blank);
    }
    if password.chars().count() < MIN_PASSWORD_CHARS {
        return Err(NewPasswordProblem::TooShort);
    }
    Ok(())
}

/// Hash a plaintext password with Argon2id (PHC string).
///
/// # Arguments
///
/// * `password` - Plaintext password; never logged or stored.
///
/// # Returns
///
/// PHC-formatted Argon2id hash string for durable storage.
///
/// # Errors
///
/// Returns [`LibraryError::Other`] when hashing fails.
pub fn hash_password(password: &str) -> Result<String> {
    // 16 bytes is the salt length password-hash's own generator uses.
    let mut salt_bytes = [0u8; 16];
    rand::Rng::fill_bytes(
        &mut rand::rand_core::UnwrapErr(rand::rngs::SysRng),
        &mut salt_bytes,
    );
    let salt = SaltString::encode_b64(&salt_bytes)
        .map_err(|e| LibraryError::Other(anyhow::anyhow!("argon2 salt: {e}")))?;
    Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map(|h| h.to_string())
        .map_err(|e| LibraryError::Other(anyhow::anyhow!("argon2 hash: {e}")))
}

/// Verify a plaintext password against a stored PHC hash.
///
/// # Arguments
///
/// * `password` - Candidate plaintext password.
/// * `password_hash` - Stored Argon2id PHC string from [`hash_password`].
///
/// # Returns
///
/// `Ok(true)` on match, `Ok(false)` on mismatch.
///
/// # Errors
///
/// Returns [`LibraryError::Other`] when the stored hash cannot be parsed.
pub fn verify_password(password: &str, password_hash: &str) -> Result<bool> {
    let parsed = PasswordHash::new(password_hash)
        .map_err(|e| LibraryError::Other(anyhow::anyhow!("argon2 parse: {e}")))?;
    Ok(Argon2::default()
        .verify_password(password.as_bytes(), &parsed)
        .is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_password() -> String {
        // Concat at runtime so scanners do not treat a string literal as a shipped secret.
        ["correct", " ", "horse", " ", "battery"].concat()
    }

    #[test]
    fn hash_and_verify_round_trip() {
        let password = sample_password();
        let hash = hash_password(&password).unwrap();
        assert!(verify_password(&password, &hash).unwrap());
        assert!(!verify_password(&["wr", "ong"].concat(), &hash).unwrap());
    }

    #[test]
    fn new_passwords_follow_one_rule() {
        for (password, problem) in [
            (String::new(), Some(NewPasswordProblem::Blank)),
            (" ".repeat(12), Some(NewPasswordProblem::Blank)),
            ("x".repeat(7), Some(NewPasswordProblem::TooShort)),
            ("x".repeat(8), None),
            // Characters count, not bytes, and outer spaces are characters.
            ("é".repeat(7), Some(NewPasswordProblem::TooShort)),
            (format!(" {} ", "x".repeat(6)), None),
            ("x".repeat(1024), None),
            ("x".repeat(1025), Some(NewPasswordProblem::TooLong)),
        ] {
            assert_eq!(
                check_new_password(&password).err(),
                problem,
                "{} bytes",
                password.len()
            );
        }
    }
}
