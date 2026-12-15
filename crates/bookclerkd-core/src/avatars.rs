//! How a user's profile picture is described on the wire, shared by the
//! account answers the session layers build. Uploading and serving
//! pictures lives in the daemon's `profile` module.

/// SHA-256 Gravatar digest when `email` is non-empty.
#[doc(hidden)]
pub fn gravatar_hash_for(email: Option<&str>) -> Option<String> {
    email
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(bookclerk_library::gravatar_hash)
}

/// Wire `avatar_source` (`auto` when the column is unset).
#[doc(hidden)]
pub fn avatar_source_wire(source: Option<&str>) -> String {
    source
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| String::from("auto"))
}
