//! The library's look: `GET /api/theme` and its style sheet and logos for
//! every page, and `/api/config/themes` for the Owner or Administrator who
//! chooses it.
//!
//! The public routes carry no patron data and need no sign-in, because the
//! sign-in page wears the look too. They serve only the frozen copy the
//! library made when the theme was chosen; no route reads a file a request
//! names.

use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use base64::Engine as _;
use bookclerk_control_plane::{
    current_theme, frozen_theme, reset_theme, selected_theme, verify_patron_administrator,
    ConfigActor,
};
use bookclerk_library::LibraryError;
use bookclerk_plugin_host::{available_themes, use_theme, AvailableTheme, PluginError};
use bookclerk_theme::{Logo, LogoSlot, Theme, ThemeRevision};
use serde::{Deserialize, Serialize};
use utoipa::openapi::schema::{ObjectBuilder, SchemaType, Type};

use crate::api::AppState;
use crate::cache_policy::{image_response, IMMUTABLE_ASSET, REVALIDATE};
use crate::http_error::ErrorMessage;

/// What a page needs to wear the library's look.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub(crate) struct ThemeJson {
    /// The theme's name.
    #[schema(example = "Reading room")]
    name: String,
    /// Digest of the frozen theme; another value means another look.
    #[schema(example = "4e5f6a7b8c9d0e1f2a3b4c5d6e7f8091a2b3c4d5e6f708192a3b4c5d6e7f8091")]
    revision: String,
    /// True for the look built into Bookclerk.
    #[schema(example = false)]
    classic: bool,
    /// The library's logo; `null` to show Bookclerk's own.
    logos: Option<ThemeLogosJson>,
    /// Every value of the theme, in the shape of a package's `theme.json`
    /// with nothing left out and each logo as its SHA-256.
    #[schema(schema_with = document_schema)]
    document: serde_json::Value,
}

/// A theme's logo, for light and dark surfaces.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub(crate) struct ThemeLogosJson {
    /// Text to show or read out in its place.
    #[schema(example = "Reading room")]
    alt: String,
    /// The logo for light surfaces.
    light: ThemeLogoJson,
    /// The logo for dark surfaces.
    dark: ThemeLogoJson,
}

/// One logo image.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub(crate) struct ThemeLogoJson {
    /// Path of the PNG on this server.
    #[schema(
        example = "/api/theme/logos/4e5f6a7b8c9d0e1f2a3b4c5d6e7f8091a2b3c4d5e6f708192a3b4c5d6e7f8091/light"
    )]
    url: String,
    /// Width in pixels.
    #[schema(example = 240)]
    width: u32,
    /// Height in pixels.
    #[schema(example = 60)]
    height: u32,
}

/// Which of a theme's logos a request names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "lowercase")]
pub(crate) enum LogoSlotName {
    /// The logo for light surfaces.
    Light,
    /// The logo for dark surfaces.
    Dark,
}

impl From<LogoSlotName> for LogoSlot {
    fn from(name: LogoSlotName) -> Self {
        match name {
            LogoSlotName::Light => Self::Light,
            LogoSlotName::Dark => Self::Dark,
        }
    }
}

/// The whole theme as JSON.
fn document(theme: &Theme) -> serde_json::Value {
    // `to_json` writes an object, so this never takes the default.
    serde_json::from_str(&theme.to_json()).unwrap_or_default()
}

/// Schema of a whole theme, with the classic look as its example.
fn document_schema() -> utoipa::openapi::schema::Schema {
    theme_schema(Type::Object.into(), "")
}

/// [`document_schema`], or `null` for a theme that can't be used.
fn optional_document_schema() -> utoipa::openapi::schema::Schema {
    theme_schema(
        SchemaType::from_iter([Type::Object, Type::Null]),
        " `null` when the theme can't be used.",
    )
}

/// An object schema of type `kind` whose description ends with `note`.
fn theme_schema(kind: SchemaType, note: &str) -> utoipa::openapi::schema::Schema {
    ObjectBuilder::new()
        .schema_type(kind)
        .description(Some(format!(
            "Every value of the theme, in the shape of a package's `theme.json` with nothing \
             left out and each logo as its SHA-256.{note}"
        )))
        .examples([document(&Theme::classic())])
        .build()
        .into()
}

/// Describes `theme` to a page.
fn describe(theme: &Theme) -> ThemeJson {
    let revision = theme.revision();
    let logo = |logo: &Logo, slot: &str| ThemeLogoJson {
        url: format!("/api/theme/logos/{}/{slot}", revision.as_str()),
        width: logo.width(),
        height: logo.height(),
    };
    ThemeJson {
        name: theme.name().to_string(),
        classic: *theme == Theme::classic(),
        logos: theme.logos().map(|logos| ThemeLogosJson {
            alt: logos.alt().to_string(),
            light: logo(logos.get(LogoSlot::Light), "light"),
            dark: logo(logos.get(LogoSlot::Dark), "dark"),
        }),
        document: document(theme),
        revision: revision.as_str().to_string(),
    }
}

/// Describes the look the library uses now: its name, its logo and every
/// color, font and measure. A theme that can't be read is answered with the
/// classic look.
#[utoipa::path(
    get,
    path = "/api/theme",
    responses(
        (status = 200, description = "The library's look.", body = ThemeJson),
    ),
)]
pub(crate) async fn get_theme(State(state): State<Arc<AppState>>) -> Json<ThemeJson> {
    let library = state.library_snapshot().await;
    Json(describe(&*current_theme(&library).await))
}

/// Serves the library's look as a style sheet: the web app's theme variables
/// for the light and the dark mode, and the look's `revision` as
/// `--library-theme`. It holds only the revision while the library uses the
/// classic look, which is built into the web app.
#[utoipa::path(
    get,
    path = "/api/theme.css",
    responses(
        (status = 200, description = "The style sheet.", body = String, content_type = "text/css; charset=utf-8", example = json!(":root {\n  --library-theme: \"ab12\";\n}\n:root:root {\n  --color-paper: #fbf7ee;\n}\n")),
        (status = 304, description = "The caller's copy is current (`If-None-Match`)."),
    ),
)]
pub(crate) async fn get_theme_css(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Response {
    let library = state.library_snapshot().await;
    let theme = current_theme(&library).await;
    // The page compares this with `GET /api/theme`, to notice a look that
    // changed between the two.
    let mut css = format!(
        ":root {{\n  --library-theme: \"{}\";\n}}\n",
        theme.revision()
    );
    if *theme != Theme::classic() {
        css.push_str(&theme.web_css());
    }
    image_response(
        &headers,
        css.into_bytes(),
        "text/css; charset=utf-8",
        REVALIDATE,
    )
}

/// Serves one logo of a theme the library uses or used lately. The address
/// carries the theme's digest, so a browser may keep the image for good.
#[utoipa::path(
    get,
    path = "/api/theme/logos/{revision}/{slot}",
    params(
        ("revision" = String, Path, description = "The theme's `revision`."),
        ("slot" = inline(LogoSlotName), Path, description = "Which logo."),
    ),
    responses(
        (status = 200, description = "The logo.", content((crate::openapi::BinaryBody = "image/png"))),
        (status = 304, description = "The caller's copy is current (`If-None-Match`)."),
        (status = 400, description = "The slot is neither `light` nor `dark`.", body = String, content_type = "text/plain", example = json!("Invalid URL: unknown variant `wide`, expected `light` or `dark`")),
        (status = 404, description = "No stored theme with a logo has this revision.", body = crate::http_error::ErrorJson),
    ),
)]
pub(crate) async fn get_theme_logo(
    State(state): State<Arc<AppState>>,
    Path((revision, slot)): Path<(String, LogoSlotName)>,
    headers: HeaderMap,
) -> Result<Response, StatusCode> {
    let revision = ThemeRevision::parse(&revision).ok_or(StatusCode::NOT_FOUND)?;
    let library = state.library_snapshot().await;
    let theme = frozen_theme(&library, &revision).await.map_err(|err| {
        tracing::warn!(error = %err, "a theme's logo can't be read");
        StatusCode::NOT_FOUND
    })?;
    let logo = theme
        .as_ref()
        .and_then(|theme| theme.logos())
        .map(|logos| logos.get(slot.into()).bytes().to_vec())
        .ok_or(StatusCode::NOT_FOUND)?;
    Ok(image_response(&headers, logo, "image/png", IMMUTABLE_ASSET))
}

/// The themes the library can choose from, and its choice.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub(crate) struct ThemesResponse {
    /// The theme in use; `null` for the classic look.
    selected: Option<SelectedThemeJson>,
    /// Every value of the classic look, for a preview, in the shape of
    /// [`ThemeJson::document`].
    #[schema(schema_with = document_schema)]
    classic: serde_json::Value,
    /// Every installed theme, by name.
    themes: Vec<AvailableThemeJson>,
}

/// The theme an administrator chose.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub(crate) struct SelectedThemeJson {
    /// Key of its package.
    #[schema(example = "cargo:https://crates.io#bookclerk-theme-reading-room")]
    key: String,
    /// Its name.
    #[schema(example = "Reading room")]
    name: String,
    /// Version it was chosen at.
    #[schema(example = "1.0.0")]
    version: String,
    /// True when the stored copy can't be read and the classic look shows in
    /// its place.
    #[schema(example = false)]
    unavailable: bool,
}

/// One theme the library can choose.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub(crate) struct AvailableThemeJson {
    /// Key to choose it by.
    #[schema(example = "cargo:https://crates.io#bookclerk-theme-reading-room")]
    key: String,
    /// Its name.
    #[schema(example = "Reading room")]
    name: String,
    /// What the package says about itself.
    #[schema(example = "Oak and green baize, after a library reading room.")]
    description: Option<String>,
    /// Version of the package.
    #[schema(example = "1.1.0")]
    version: String,
    /// True when the library uses exactly this theme. False for the chosen
    /// theme's package once it has another version to apply.
    #[schema(example = true)]
    in_use: bool,
    /// Why it can't be used; `null` when it can.
    #[schema(example = json!(null))]
    problem: Option<String>,
    /// Every value of it, for a preview, in the shape of
    /// [`ThemeJson::document`]; `null` when it can't be used.
    #[schema(schema_with = optional_document_schema)]
    document: Option<serde_json::Value>,
    /// Its logo for light surfaces as a `data:` address; `null` without one.
    #[schema(example = "data:image/png;base64,iVBORw0KGgo=")]
    logo: Option<String>,
}

impl AvailableThemeJson {
    /// Projects `theme`; `current` is the revision the library uses.
    fn new(theme: AvailableTheme, current: Option<&str>) -> Self {
        let (checked, problem) = match theme.theme {
            Ok(checked) => (Some(checked), None),
            Err(problem) => (None, Some(problem)),
        };
        let checked = checked.as_ref();
        Self {
            in_use: checked.is_some_and(|theme| Some(theme.revision().as_str()) == current),
            document: checked.map(document),
            logo: checked.and_then(|theme| theme.logos()).map(|logos| {
                let png = logos.get(LogoSlot::Light).bytes();
                let encoded = base64::engine::general_purpose::STANDARD.encode(png);
                format!("data:image/png;base64,{encoded}")
            }),
            key: theme.plugin_key,
            name: theme.name,
            description: theme.description,
            version: theme.version,
            problem,
        }
    }
}

/// The themes `library` can choose from, and its choice.
async fn themes_response(state: &AppState) -> Result<ThemesResponse, Response> {
    let library = state.library_snapshot().await;
    let config = state.config.read().await.clone();
    let selection = selected_theme(&library).await.unwrap_or_else(|err| {
        tracing::warn!(error = %err, "the library's theme choice can't be read");
        None
    });
    let themes = available_themes(&library, &config)
        .await
        .map_err(|err| failed(&err, "the themes could not be read"))?;
    let current = selection.as_ref().map(|chosen| chosen.revision.as_str());
    let themes = themes
        .into_iter()
        .map(|theme| AvailableThemeJson::new(theme, current))
        .collect();
    let selected = match &selection {
        None => None,
        Some(chosen) => {
            let shown = current_theme(&library).await;
            let unavailable = shown.revision().as_str() != chosen.revision;
            Some(SelectedThemeJson {
                key: chosen.plugin_key.clone(),
                name: shown.name().to_string(),
                version: chosen.version.clone(),
                unavailable,
            })
        }
    };
    Ok(ThemesResponse {
        selected,
        classic: document(&Theme::classic()),
        themes,
    })
}

/// Lists the installed themes, each with every value for a preview, and says
/// which one the library uses.
#[utoipa::path(
    get,
    path = "/api/config/themes",
    responses(
        (status = 200, description = "The themes and the choice.", body = ThemesResponse),
        (status = 500, description = "The installed plugins could not be read.", body = ErrorMessage, example = json!({"error": "the themes could not be read"})),
    ),
)]
pub(crate) async fn get_themes(
    State(state): State<Arc<AppState>>,
) -> Result<Json<ThemesResponse>, Response> {
    themes_response(&state).await.map(Json)
}

/// `PUT /api/config/themes` body.
#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ChooseThemeBody {
    /// The theme to use; `null` for the classic look.
    #[serde(deserialize_with = "Option::deserialize")]
    theme: Option<ThemeChoice>,
}

/// A theme from the list, as it was shown.
#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ThemeChoice {
    /// Its `key`.
    #[schema(example = "cargo:https://crates.io#bookclerk-theme-reading-room")]
    key: String,
    /// Its `version`, so what is applied is what was looked at.
    #[schema(example = "1.1.0")]
    version: String,
}

/// Chooses the library's look for every patron's web app and for the email
/// Bookclerk sends, or goes back to the classic one. The theme is copied into
/// the library, so changing or updating its package changes nothing until it
/// is chosen again.
#[utoipa::path(
    put,
    path = "/api/config/themes",
    request_body = ChooseThemeBody,
    responses(
        (status = 200, description = "The themes and the choice after the change.", body = ThemesResponse),
        (status = 400, description = "The theme breaks a rule of the format and can't be used.", body = ErrorMessage, example = json!({"error": "theme `reading-room`: light.text on light.page: contrast 2.1, needs 4.5"})),
        (status = 403, description = "The caller is no longer an active Owner or Administrator.", body = ErrorMessage, example = json!({"error": "only an Owner or an Administrator can choose the look"})),
        (status = 404, description = "No such theme is installed.", body = ErrorMessage, example = json!({"error": "that theme is not installed"})),
        (status = 409, description = "The package has another version by now, or the choice kept changing; read the list again.", body = ErrorMessage, example = json!({"error": "that theme is at version 1.2.0 now; look at it again"})),
        (status = 415, description = "The request did not declare a JSON body.", body = String, content_type = "text/plain", example = json!("Expected request with `Content-Type: application/json`")),
        (status = 422, description = "The JSON does not fit the body.", body = String, content_type = "text/plain", example = json!("Failed to deserialize the JSON body into the target type: missing field `theme` at line 1 column 2")),
        (status = 500, description = "The choice could not be saved.", body = ErrorMessage, example = json!({"error": "the look could not be saved"})),
    ),
)]
pub(crate) async fn put_theme(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<ChooseThemeBody>,
) -> Result<Json<ThemesResponse>, Response> {
    let library = state.library_snapshot().await;
    let user_id = crate::auth::library_administrator(&state, &headers, None)
        .await
        .map_err(|refusal| refusal.answer(forbidden))?;
    let actor = match user_id {
        None => ConfigActor::Operator {
            id: "operator".into(),
        },
        Some(user_id) => verify_patron_administrator(&library, user_id)
            .await
            .map_err(|_| forbidden(StatusCode::FORBIDDEN))?,
    };
    let (changed, chosen) = match body.theme {
        None => {
            let changed = reset_theme(&library, &actor)
                .await
                .map_err(|err| match err {
                    LibraryError::Conflict(detail) => answer(StatusCode::CONFLICT, detail),
                    other => failed(&other, "the look could not be saved"),
                })?;
            (changed, None)
        }
        Some(choice) => {
            let config = state.config.read().await.clone();
            let theme = available_themes(&library, &config)
                .await
                .map_err(|err| failed(&err, "the themes could not be read"))?
                .into_iter()
                .find(|theme| theme.plugin_key == choice.key)
                .ok_or_else(|| answer(StatusCode::NOT_FOUND, "that theme is not installed"))?;
            if theme.version != choice.version {
                let message = format!(
                    "that theme is at version {} now; look at it again",
                    theme.version
                );
                return Err(answer(StatusCode::CONFLICT, message));
            }
            if let Err(problem) = &theme.theme {
                return Err(answer(StatusCode::BAD_REQUEST, problem));
            }
            let changed = use_theme(&library, &actor, &theme)
                .await
                .map_err(|err| match err {
                    PluginError::Conflict(detail) => answer(StatusCode::CONFLICT, detail),
                    other => failed(&other, "the look could not be saved"),
                })?;
            (changed, Some(choice))
        }
    };
    if changed {
        let by = user_id.map_or_else(|| "operator".to_string(), |id| format!("user:{id}"));
        let detail = serde_json::json!({
            "plugin_key": chosen.as_ref().map(|choice| &choice.key),
            "version": chosen.as_ref().map(|choice| &choice.version),
        })
        .to_string();
        let _ = library
            .insert_security_audit_event(&by, "library_theme", Some(&detail))
            .await;
        crate::live::poke(bookclerk_control_plane::LiveTopic::Theme);
    }
    themes_response(&state).await.map(Json)
}

/// A JSON error answer.
fn answer(status: StatusCode, message: impl std::fmt::Display) -> Response {
    (status, Json(ErrorMessage::new(message))).into_response()
}

/// The answer for a caller who may not choose.
fn forbidden(status: StatusCode) -> Response {
    let message = match status {
        StatusCode::UNAUTHORIZED => "sign in first",
        StatusCode::FORBIDDEN => "only an Owner or an Administrator can choose the look",
        _ => "your permissions could not be read",
    };
    answer(status, message)
}

/// The answer for a read or write that failed; the cause goes to the log.
fn failed(err: &dyn std::error::Error, message: &str) -> Response {
    tracing::error!(error = %err, "{message}");
    answer(StatusCode::INTERNAL_SERVER_ERROR, message)
}
