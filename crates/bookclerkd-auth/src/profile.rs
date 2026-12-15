//! Self-service profile (display name, email, avatar) for first-party users.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{Path as AxumPath, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::{Deserialize, Serialize};

use crate::api::AppState;
use crate::auth;

/// Maximum uploaded avatar payload (bytes).
const AVATAR_MAX_BYTES: usize = 1_500_000;
/// Filename extensions (and Content-Type) accepted for stored avatars.
const AVATAR_KINDS: &[(&str, &str)] = &[
    ("jpg", "image/jpeg"),
    ("jpeg", "image/jpeg"),
    ("png", "image/png"),
    ("webp", "image/webp"),
];
/// Maximum display-name length after trim.
const DISPLAY_NAME_MAX: usize = 80;

/// JSON body for `PATCH /api/auth/profile`.
#[derive(Debug, Deserialize, utoipa::ToSchema)]
pub struct PatchProfileRequest {
    /// Replacement display name; empty or whitespace clears the field.
    #[serde(default)]
    #[schema(example = "Dana Reader")]
    pub display_name: Option<String>,
    /// Replacement email; empty or whitespace clears the field.
    #[serde(default)]
    #[schema(example = "dana@example.com")]
    pub email: Option<String>,
    /// Picture choice (`auto`, `monogram`, `gravatar`, `upload`, or `sso:{id}`).
    #[serde(default)]
    #[schema(example = "gravatar")]
    pub avatar_source: Option<String>,
}

/// Sniffed avatar kind: filename extension.
#[doc(hidden)]
pub struct AvatarKind {
    /// File extension without a leading dot (`png`, `jpg`, `webp`).
    pub ext: &'static str,
}

/// `{files_dir}/avatars` join used as the containment root for avatar I/O.
fn avatars_dir(files_dir: &Path) -> PathBuf {
    files_dir.join("avatars")
}

/// Absolute path of a stored avatar for `user_id` with `ext`.
///
/// `user_id` is numeric and `ext` must be an allowlisted kind, so the file name
/// cannot contain path separators. The trusted operator `files_dir` is used as
/// configured (including relative/`..` components); containment is the
/// `avatars/` join plus `starts_with` on that directory.
fn avatar_path_with_ext(files_dir: &Path, user_id: i64, ext: &str) -> Option<PathBuf> {
    if !AVATAR_KINDS.iter().any(|(kind, _)| *kind == ext) {
        return None;
    }
    let dir = avatars_dir(files_dir);
    let path = dir.join(format!("{user_id}.{ext}"));
    if path.starts_with(&dir) {
        Some(path)
    } else {
        None
    }
}

/// Stored avatar path and content type when a file exists.
fn existing_avatar(files_dir: &Path, user_id: i64) -> Option<(PathBuf, &'static str)> {
    let dir = avatars_dir(files_dir);
    let Ok(dir_canon) = dir.canonicalize() else {
        return None;
    };
    for (ext, content_type) in AVATAR_KINDS {
        let Some(path) = avatar_path_with_ext(files_dir, user_id, ext) else {
            continue;
        };
        let Some(name) = path.file_name() else {
            continue;
        };
        let candidate = dir_canon.join(name);
        if !candidate.starts_with(&dir_canon) {
            continue;
        }
        match std::fs::symlink_metadata(&candidate) {
            Ok(meta) if meta.file_type().is_symlink() => continue,
            Ok(meta) if meta.is_file() => {}
            _ => continue,
        }
        return Some((candidate, *content_type));
    }
    None
}

/// True when a stored avatar file exists for `user_id`.
#[doc(hidden)]
pub fn avatar_exists(files_dir: &Path, user_id: i64) -> bool {
    existing_avatar(files_dir, user_id).is_some()
}

/// Best-effort delete of a stored avatar; missing files are ignored.
///
/// Unlinks the intended directory entry under the canonical `avatars/` dir
/// without following a leaf symlink (so `7.png -> 8.png` removes the link,
/// not user 8's bytes; `7.png -> /outside` removes the link, not the target).
#[doc(hidden)]
pub fn remove_avatar(files_dir: &Path, user_id: i64) {
    let dir = avatars_dir(files_dir);
    let Ok(dir_canon) = dir.canonicalize() else {
        return;
    };
    for (ext, _) in AVATAR_KINDS {
        let leaf = format!("{user_id}.{ext}");
        if leaf.contains("..") || leaf.contains('/') || leaf.contains('\\') {
            continue;
        }
        let path = dir_canon.join(&leaf);
        // Parent is already canonical; lexical `starts_with` confines the join
        // before we unlink the leaf entry (not its resolved target).
        if !path.starts_with(&dir_canon) {
            continue;
        }
        match std::fs::remove_file(&path) {
            Ok(()) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => {
                tracing::warn!(error = %err, user_id, "failed to remove profile avatar");
            }
        }
    }
}

/// Unique same-directory staging path for an atomic avatar replace.
fn staging_avatar_path(dir: &Path, dest: &Path) -> PathBuf {
    let name = dest
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("avatar.bin");
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let nonce: u64 = rand::random();
    dir.join(format!(
        ".{name}.tmp-{}-{nonce:016x}-{n}",
        std::process::id()
    ))
}

/// Replace `to` with staging file `from` without following a leaf symlink at `to`.
///
/// Unix `rename` replaces the directory entry. Windows `std::fs::rename` cannot
/// replace an existing file, so this uses `MoveFileExW(REPLACE_EXISTING |
/// WRITE_THROUGH)` (same pattern as `bookclerk-config`).
fn replace_avatar_entry(from: &Path, to: &Path) -> std::io::Result<()> {
    #[cfg(not(windows))]
    {
        std::fs::rename(from, to)
    }
    #[cfg(windows)]
    {
        avatar_replace_windows(from, to)
    }
}

#[cfg(windows)]
#[allow(unsafe_code)] // MoveFileExW FFI — same boundary as bookclerk-config.
fn avatar_replace_windows(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
    };

    fn wide(path: &Path) -> Vec<u16> {
        path.as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }
    let src = wide(from);
    let dst = wide(to);
    // SAFETY: `src` and `dst` are NUL-terminated wide paths that outlive the call.
    let ok = unsafe {
        MoveFileExW(
            src.as_ptr(),
            dst.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    if ok == 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(())
    }
}

/// Write `bytes` to `dest` via same-dir temp + atomic replace.
///
/// `dir` must already be the canonical `avatars/` directory. A pre-existing
/// leaf symlink at `dest` is replaced as a directory entry (not followed).
/// Staging is created with `create_new` so an unexpected existing entry is not
/// truncated or followed; cleanup only runs after this open succeeds.
///
/// # Errors
///
/// Returns the I/O error when the file cannot be written or moved into place.
#[doc(hidden)]
pub fn write_avatar_atomic(dir: &Path, dest: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if !dest.starts_with(dir) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "avatar destination escapes avatars directory",
        ));
    }
    let staging = staging_avatar_path(dir, dest);
    if !staging.starts_with(dir) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "avatar staging path escapes avatars directory",
        ));
    }
    use std::fs::OpenOptions;
    use std::io::Write;
    // Exclusive create: do not truncate/follow an unexpected existing entry.
    // `?` returns before any cleanup, so open failure never unlinks a foreign path.
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&staging)?;
    if let Err(err) = (|| {
        file.write_all(bytes)?;
        file.sync_all()?;
        Ok::<(), std::io::Error>(())
    })() {
        let _ = std::fs::remove_file(&staging);
        return Err(err);
    }
    match replace_avatar_entry(&staging, dest) {
        Ok(()) => Ok(()),
        Err(err) => {
            let _ = std::fs::remove_file(&staging);
            Err(err)
        }
    }
}

/// Files directory from live config, when [`bookclerk_config::Config::load`] populated paths.
#[doc(hidden)]
pub async fn files_dir(state: &AppState) -> Option<PathBuf> {
    let cfg = state.config.read().await;
    cfg.paths.as_ref().map(|p| p.files_dir.clone())
}

pub use bookclerkd_core::avatars::{avatar_source_wire, gravatar_hash_for};

#[derive(Debug, Serialize, utoipa::ToSchema)]
/// JSON body after `PATCH /api/auth/profile`.
pub struct ProfileChanged {
    /// Always `true` on this success path.
    #[schema(example = true)]
    pub ok: bool,
    /// The profile after the change, as `GET /api/auth/me` reports it.
    pub user: auth::AuthMeUser,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
/// JSON body after the caller's avatar was stored or removed.
pub struct AvatarChanged {
    /// Always `true` on this success path.
    #[schema(example = true)]
    pub ok: bool,
    /// Whether an uploaded picture is stored now.
    #[schema(example = true)]
    pub has_avatar: bool,
    /// Present only after an upload, always `upload`; absent after a removal
    /// (the stored source is then unchanged unless it was `upload`).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "upload")]
    pub avatar_source: Option<&'static str>,
}

/// Profile snapshot including resolved avatar choices.
pub(crate) async fn profile_user(
    library: &bookclerk_library::LibraryStore,
    covers: &crate::covers::CoverService,
    user: &bookclerk_library::UserRecord,
    files: Option<&Path>,
) -> auth::AuthMeUser {
    auth::attach_avatar_fields(library, covers, auth::auth_me_user(user), files).await
}

/// Resolves the signed-in first-party user; impersonation and operator-only sessions are refused.
///
/// # Errors
///
/// 403 for an impersonating or operator-only session or an identity with
/// no user, 401 when nobody is signed in, and the session-check 503 when
/// the session could not be checked.
pub(crate) async fn require_self_user_id(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<i64, auth::CallerRefusal> {
    let auth = state.auth_snapshot().await;
    if let Some(op) = auth::resolve_operator_session(state, &auth, headers).await {
        if op.impersonating_user_id.is_some() {
            return Err(StatusCode::FORBIDDEN.into());
        }
        return Ok(op.elevated_from_user_id.ok_or(StatusCode::FORBIDDEN)?);
    }
    let library = state.library_snapshot().await;
    let identity = auth::require_portal_identity(&library, headers).await?;
    Ok(identity.user_id.ok_or(StatusCode::FORBIDDEN)?)
}

/// Updates the caller's display name and/or email.
///
/// # Errors
///
/// Returns the caller refusal (`401`, or `403` when the caller is known but not allowed), or the failure status it carries, when the request is not served.
#[utoipa::path(
    patch,
    path = "/api/auth/profile",
    request_body = PatchProfileRequest,
    responses(
        (status = 200, description = "The profile after the change.", body = ProfileChanged),
        (status = 401, description = "The caller is not signed in."),
        (status = 403, description = "The session is impersonating a user, is a plain operator session, or has no first-party user."),
        (status = 400, description = "A value is invalid (`display_name_too_long`, `invalid_email`, `invalid_avatar_source`), or the body sets none of the three fields (the standard error body).", body = crate::http_error::ErrorJson, examples(
            ("display_name_too_long" = (summary = "The display name is too long.", value = json!({"error": "display_name_too_long", "message": "Display name must be 80 characters or fewer.", "status": 400}))),
            ("invalid_email" = (summary = "The email is invalid.", value = json!({"error": "invalid_email", "message": "Enter a valid email address.", "status": 400}))),
            ("invalid_avatar_source" = (summary = "The picture source is invalid.", value = json!({"error": "invalid_avatar_source", "message": "Choose a valid picture source.", "status": 400}))),
            ("nothing_to_change" = (summary = "The body changes nothing.", value = json!({"error": "bad_request", "message": "The request could not be understood.", "status": 400}))),
        )),
        (status = 404, description = "The caller's user no longer exists."),
        (status = 409, description = "The email is used by another account (`email_in_use`), or another change to the address landed while this one was being applied (`email_changed`; reload and try again). It does not detect a change made before this request read the address, so it does not reject a stale form.", body = crate::http_error::ErrorJson, example = json!({"error": "email_in_use", "message": "That email is already used by another account.", "status": 409})),
        (status = 500, description = "The library could not be read or written."),
    ),
)]
pub async fn patch_profile(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<PatchProfileRequest>,
) -> Result<Response, auth::CallerRefusal> {
    if body.display_name.is_none() && body.email.is_none() && body.avatar_source.is_none() {
        return Err(StatusCode::BAD_REQUEST.into());
    }
    let user_id = require_self_user_id(&state, &headers).await?;
    let library = state.library_snapshot().await;
    let mut user = library
        .get_user(user_id)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .ok_or(StatusCode::NOT_FOUND)?;

    if let Some(raw) = body.display_name.as_deref() {
        let trimmed = raw.trim();
        if trimmed.len() > DISPLAY_NAME_MAX {
            return Ok(crate::auth::json_auth_error(
                StatusCode::BAD_REQUEST,
                "display_name_too_long",
                "Display name must be 80 characters or fewer.",
            ));
        }
        user = library
            .set_user_display_name(user_id, Some(trimmed))
            .await
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    }

    if let Some(raw) = body.email.as_deref() {
        let before = user.email.clone();
        user = match library.set_user_email(user_id, Some(raw)).await {
            Ok(u) => u,
            Err(bookclerk_library::LibraryError::InvalidEmail) => {
                return Ok(crate::auth::json_auth_error(
                    StatusCode::BAD_REQUEST,
                    "invalid_email",
                    "Enter a valid email address.",
                ));
            }
            // A unique-index refusal can arrive as a `Conflict`; it is checked
            // first so a taken address is not reported as a changed one.
            Err(err) if is_unique_violation(&err) => {
                return Ok(crate::auth::json_auth_error(
                    StatusCode::CONFLICT,
                    "email_in_use",
                    "That email is already used by another account.",
                ));
            }
            Err(bookclerk_library::LibraryError::Conflict(_)) => {
                return Ok(crate::auth::json_auth_error(
                    StatusCode::CONFLICT,
                    "email_changed",
                    "Your email address changed meanwhile. Reload and try again.",
                ));
            }
            Err(_) => return Err(StatusCode::INTERNAL_SERVER_ERROR.into()),
        };
        // A new address is unverified until a link mailed to it is used.
        if let Some(address) = user
            .email
            .as_deref()
            .filter(|now| before.as_deref() != Some(*now))
        {
            crate::account_mail::queue_verification_if_ready(&state, user_id, address).await;
        }
    }

    if let Some(raw) = body.avatar_source.as_deref() {
        let parsed = match parse_avatar_source(&library, user_id, raw).await {
            Ok(value) => value,
            Err(StatusCode::BAD_REQUEST) => {
                return Ok(crate::auth::json_auth_error(
                    StatusCode::BAD_REQUEST,
                    "invalid_avatar_source",
                    "Choose a valid picture source.",
                ));
            }
            Err(_) => return Err(StatusCode::INTERNAL_SERVER_ERROR.into()),
        };
        user = library
            .set_user_avatar_source(user_id, parsed.as_deref())
            .await
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    }

    let _ = library
        .insert_security_audit_event(
            &format!("user:{user_id}"),
            "profile_patch",
            Some(&format!(r#"{{"user_id":{user_id}}}"#)),
        )
        .await;

    let files = files_dir(&state).await;
    Ok(Json(ProfileChanged {
        ok: true,
        user: profile_user(&library, &state.covers, &user, files.as_deref()).await,
    })
    .into_response())
}

/// Whether the caller's books are listed to the libraries this install is
/// a branch of (`GET` / `PUT /api/auth/profile/catalog-listing`).
#[derive(Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CatalogListing {
    /// `true` (the default): the libraries this install joined can see,
    /// when they ask, that it can supply the caller's books. `false` keeps
    /// them out of those answers; the owner's books are always listed.
    #[schema(example = true)]
    pub listed: bool,
}

/// The caller's listing choice and how many libraries it applies to.
#[derive(Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct CatalogListingView {
    /// The caller's choice; see [`CatalogListing::listed`].
    #[schema(example = true)]
    pub listed: bool,
    /// Libraries this install is currently a branch of (active links).
    /// With none, the choice has no effect yet, and the app hides it.
    #[schema(example = 1)]
    pub libraries: u32,
    /// `true` for an active Owner: an Owner's books are always listed, so
    /// `listed` has no effect and the app shows that instead of the toggle.
    #[schema(example = false)]
    pub always_listed: bool,
}

/// The listing view of `user_id`, whose stored choice is `listed`.
async fn catalog_listing_view(
    library: &bookclerk_library::LibraryStore,
    user_id: i64,
    listed: bool,
) -> Result<CatalogListingView, StatusCode> {
    let always_listed = bookclerk_library::control_plane::catalog_listing_always(library, user_id)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(CatalogListingView {
        listed,
        libraries: active_libraries(library).await?,
        always_listed,
    })
}

/// The number of libraries this install is currently a branch of.
async fn active_libraries(library: &bookclerk_library::LibraryStore) -> Result<u32, StatusCode> {
    let links = bookclerk_library::control_plane::list_library_links(library)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(u32::try_from(links.iter().filter(|l| l.state == "active").count()).unwrap_or(u32::MAX))
}

/// Reads whether the caller's books are listed to the libraries this
/// install is a branch of.
///
/// # Errors
///
/// Returns the caller refusal (`401`, or `403` when the caller is known but not allowed), or the failure status it carries, when the request is not served.
#[utoipa::path(
    get,
    path = "/api/auth/profile/catalog-listing",
    responses(
        (status = 200, description = "The caller's listing choice.", body = CatalogListingView),
        (status = 401, description = "The caller is not signed in."),
        (status = 403, description = "The session is impersonating a user, is a plain operator session, or has no first-party user."),
        (status = 500, description = "The library could not be read."),
    ),
)]
pub async fn get_catalog_listing(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<CatalogListingView>, auth::CallerRefusal> {
    let user_id = require_self_user_id(&state, &headers).await?;
    let library = state.library_snapshot().await;
    let opted_out = bookclerk_library::control_plane::catalog_listing_opted_out(&library, user_id)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(
        catalog_listing_view(&library, user_id, !opted_out).await?,
    ))
}

/// Sets whether the caller's books are listed to the libraries this install
/// is a branch of.
///
/// # Errors
///
/// Returns the caller refusal (`401`, or `403` when the caller is known but not allowed), or the failure status it carries, when the request is not served.
#[utoipa::path(
    put,
    path = "/api/auth/profile/catalog-listing",
    request_body = CatalogListing,
    responses(
        (status = 200, description = "The caller's listing choice after the change.", body = CatalogListingView),
        (status = 401, description = "The caller is not signed in."),
        (status = 403, description = "The session is impersonating a user, is a plain operator session, or has no first-party user."),
        (status = 500, description = "The library could not be written."),
    ),
)]
pub async fn put_catalog_listing(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<CatalogListing>,
) -> Result<Json<CatalogListingView>, auth::CallerRefusal> {
    let user_id = require_self_user_id(&state, &headers).await?;
    let library = state.library_snapshot().await;
    bookclerk_library::control_plane::set_catalog_listing_opt_out(&library, user_id, !body.listed)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let _ = library
        .insert_security_audit_event(
            &format!("user:{user_id}"),
            "catalog_listing_changed",
            Some(&format!(
                r#"{{"user_id":{user_id},"listed":{}}}"#,
                body.listed
            )),
        )
        .await;
    Ok(Json(
        catalog_listing_view(&library, user_id, body.listed).await?,
    ))
}

/// Accepts a JPEG/PNG/WebP upload and stores it under `files_dir/avatars`.
///
/// # Errors
///
/// Returns the caller refusal (`401`, or `403` when the caller is known but not allowed), or the failure status it carries, when the request is not served.
#[utoipa::path(
    put,
    path = "/api/auth/profile/avatar",
    request_body(content = crate::openapi::BinaryBody, content_type = "image/*"),
    responses(
        (status = 200, description = "The avatar was stored.", body = AvatarChanged),
        (status = 401, description = "The caller is not signed in."),
        (status = 403, description = "The session is impersonating a user, is a plain operator session, or has no first-party user."),
        (status = 400, description = "The body is empty or not a JPEG, PNG or WebP image."),
        (status = 413, description = "The image is larger than 1.5 MB."),
        (status = 500, description = "The files directory is unknown, or the image could not be written."),
    ),
)]
pub async fn put_avatar(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, auth::CallerRefusal> {
    let user_id = require_self_user_id(&state, &headers).await?;
    if body.len() > AVATAR_MAX_BYTES {
        return Err(StatusCode::PAYLOAD_TOO_LARGE.into());
    }
    if body.is_empty() {
        return Err(StatusCode::BAD_REQUEST.into());
    }
    let files = files_dir(&state)
        .await
        .ok_or(StatusCode::INTERNAL_SERVER_ERROR)?;
    let kind = sniff_avatar(&body).ok_or(StatusCode::BAD_REQUEST)?;
    let dir = avatars_dir(&files);
    tokio::fs::create_dir_all(&dir)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    // Prefer the canonical avatars directory once it exists so writes cannot
    // follow a replaced leaf symlink under a non-canonical join.
    let dir = dir
        .canonicalize()
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    remove_avatar(&files, user_id);
    let leaf = format!("{user_id}.{}", kind.ext);
    // Single-component leaf: reject separators / `..` before join (CodeQL
    // DotDotCheck + lexical deny). `user_id` is i64 so this is belt-and-braces.
    if leaf.contains("..") || leaf.contains('/') || leaf.contains('\\') {
        return Err(StatusCode::INTERNAL_SERVER_ERROR.into());
    }
    let dest = dir.join(&leaf);
    if !dest.starts_with(&dir) {
        return Err(StatusCode::INTERNAL_SERVER_ERROR.into());
    }
    // Same-dir temp + atomic replace so a leftover leaf symlink is overwritten
    // as a directory entry instead of followed (see `write_avatar_atomic`).
    // Run on a blocking pool so sync_all cannot stall a Tokio worker.
    let dir_c = dir.clone();
    let dest_c = dest.clone();
    let bytes = body.to_vec();
    bookclerk_config::task::spawn_blocking(move || write_avatar_atomic(&dir_c, &dest_c, &bytes))
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    let library = state.library_snapshot().await;
    let _ = library
        .set_user_avatar_source(user_id, Some("upload"))
        .await;
    let _ = library
        .insert_security_audit_event(
            &format!("user:{user_id}"),
            "profile_avatar_put",
            Some(&format!(r#"{{"user_id":{user_id}}}"#)),
        )
        .await;

    Ok(Json(AvatarChanged {
        ok: true,
        has_avatar: true,
        avatar_source: Some("upload"),
    })
    .into_response())
}

/// Removes the caller's stored avatar, if any.
///
/// # Errors
///
/// Returns the caller refusal (`401`, or `403` when the caller is known but not allowed), or the failure status it carries, when the request is not served.
#[utoipa::path(
    delete,
    path = "/api/auth/profile/avatar",
    responses(
        (status = 200, description = "The avatar was removed.", body = AvatarChanged, example = json!({"ok": true, "has_avatar": false})),
        (status = 401, description = "The caller is not signed in."),
        (status = 403, description = "The session is impersonating a user, is a plain operator session, or has no first-party user."),
        (status = 500, description = "The files directory is unknown."),
    ),
)]
pub async fn delete_avatar(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Response, auth::CallerRefusal> {
    let user_id = require_self_user_id(&state, &headers).await?;
    let files = files_dir(&state)
        .await
        .ok_or(StatusCode::INTERNAL_SERVER_ERROR)?;
    remove_avatar(&files, user_id);
    let library = state.library_snapshot().await;
    if let Ok(Some(user)) = library.get_user(user_id).await {
        if user.avatar_source.as_deref() == Some("upload") {
            let _ = library.set_user_avatar_source(user_id, None).await;
        }
    }
    let _ = library
        .insert_security_audit_event(
            &format!("user:{user_id}"),
            "profile_avatar_delete",
            Some(&format!(r#"{{"user_id":{user_id}}}"#)),
        )
        .await;
    Ok(Json(AvatarChanged {
        ok: true,
        has_avatar: false,
        avatar_source: None,
    })
    .into_response())
}

/// Serves a stored avatar JPEG for any authenticated household member.
///
/// # Errors
///
/// Returns the HTTP status the route answers with when the caller is not allowed, the request is malformed or the store fails.
#[utoipa::path(
    get,
    path = "/api/users/{id}/avatar",
    params(("id" = i64, Path, description = "User id.")),
    responses(
        (status = 200, description = "The avatar.", content(
            (crate::openapi::BinaryBody = "image/jpeg"),
            (crate::openapi::BinaryBody = "image/png"),
            (crate::openapi::BinaryBody = "image/webp"),
        )),
        (status = 401, description = "The caller is not signed in."),
        (status = 404, description = "No such user, or the user has no avatar."),
        (status = 500, description = "The user could not be read."),
    ),
)]
pub async fn get_avatar(
    State(state): State<Arc<AppState>>,
    AxumPath(user_id): AxumPath<i64>,
) -> Result<Response, StatusCode> {
    let library = state.library_snapshot().await;
    let _user = library
        .get_user(user_id)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .ok_or(StatusCode::NOT_FOUND)?;
    let files = files_dir(&state).await.ok_or(StatusCode::NOT_FOUND)?;
    let dir = avatars_dir(&files);
    let Ok(dir_canon) = dir.canonicalize() else {
        return Err(StatusCode::NOT_FOUND);
    };
    let mut found: Option<(PathBuf, &'static str)> = None;
    for (ext, content_type) in AVATAR_KINDS {
        let leaf = format!("{user_id}.{ext}");
        if leaf.contains("..") || leaf.contains('/') || leaf.contains('\\') {
            continue;
        }
        let candidate = dir_canon.join(&leaf);
        if !candidate.starts_with(&dir_canon) {
            continue;
        }
        // Serve the owned directory entry only — refuse peer/outside leaf links.
        match std::fs::symlink_metadata(&candidate) {
            Ok(meta) if meta.file_type().is_symlink() => continue,
            Ok(meta) if meta.is_file() => {}
            _ => continue,
        }
        found = Some((candidate, *content_type));
        break;
    }
    let (path, content_type) = found.ok_or(StatusCode::NOT_FOUND)?;
    let bytes = tokio::fs::read(&path)
        .await
        .map_err(|_| StatusCode::NOT_FOUND)?;
    Ok((
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, content_type),
            (header::CACHE_CONTROL, "private, max-age=60"),
        ],
        bytes,
    )
        .into_response())
}

/// Identifies JPEG, PNG, or WebP from magic bytes.
#[doc(hidden)]
pub fn sniff_avatar(bytes: &[u8]) -> Option<AvatarKind> {
    if bytes.len() >= 3 && bytes[0] == 0xff && bytes[1] == 0xd8 && bytes[2] == 0xff {
        return Some(AvatarKind { ext: "jpg" });
    }
    if bytes.len() >= 8 && bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]) {
        return Some(AvatarKind { ext: "png" });
    }
    if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        return Some(AvatarKind { ext: "webp" });
    }
    None
}

/// Parses `auto` / `monogram` / `gravatar` / `upload` / `sso:{id}` for the caller.
async fn parse_avatar_source(
    library: &bookclerk_library::LibraryStore,
    user_id: i64,
    raw: &str,
) -> Result<Option<String>, StatusCode> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("auto") {
        return Ok(None);
    }
    let lower = trimmed.to_ascii_lowercase();
    match lower.as_str() {
        "monogram" | "gravatar" | "upload" => Ok(Some(lower)),
        s if s.starts_with("sso:") => {
            let id: i64 = s[4..].parse().map_err(|_| StatusCode::BAD_REQUEST)?;
            let ident = library
                .get_portal_identity_by_id(id)
                .await
                .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
                .ok_or(StatusCode::BAD_REQUEST)?;
            if ident.user_id != Some(user_id) {
                return Err(StatusCode::BAD_REQUEST);
            }
            if ident
                .picture_url
                .as_deref()
                .map(str::trim)
                .is_none_or(|u| u.is_empty())
            {
                return Err(StatusCode::BAD_REQUEST);
            }
            Ok(Some(format!("sso:{id}")))
        }
        _ => Err(StatusCode::BAD_REQUEST),
    }
}

/// True when a SeaORM/SQLite unique index rejected the write (typically email).
pub(crate) fn is_unique_violation(err: &bookclerk_library::LibraryError) -> bool {
    let text = err.to_string().to_ascii_lowercase();
    text.contains("unique") || text.contains("constraint")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn avatar_paths_stay_under_avatars_dir() {
        let dir = PathBuf::from("/tmp/bookclerk-files");
        let path = avatar_path_with_ext(&dir, 7, "png").expect("png");
        assert!(path.starts_with(dir.join("avatars")));
        assert_eq!(path.file_name().and_then(|n| n.to_str()), Some("7.png"));
        assert!(avatar_path_with_ext(&dir, 7, "exe").is_none());
        // Trusted files_dir is used verbatim (including `..`); the leaf name is
        // still numeric + allowlisted and stays under that dir's `avatars/`.
        let nested = avatar_path_with_ext(Path::new("/tmp/bookclerk-files/../data"), 7, "png")
            .expect("verbatim files_dir");
        assert_eq!(
            nested,
            PathBuf::from("/tmp/bookclerk-files/../data/avatars/7.png")
        );
    }

    #[test]
    fn existing_avatar_refuses_leaf_symlink() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let files = tmp.path();
        let avatars = files.join("avatars");
        std::fs::create_dir_all(&avatars).expect("avatars");
        let outside = tmp.path().join("outside.png");
        std::fs::write(&outside, b"nope").expect("outside");
        let link = avatars.join("7.png");
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&outside, &link).expect("symlink");
            assert!(existing_avatar(files, 7).is_none());
        }
        #[cfg(not(unix))]
        {
            let _ = (outside, link);
        }
    }
}
