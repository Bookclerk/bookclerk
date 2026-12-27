//! Which theme the library uses: the `core.theme` library document.
//!
//! An administrator chooses a theme from an installed package. The host
//! freezes it then (`LibraryStore::store_theme`), and everything that shows
//! the look, the web app and email alike, reads the frozen copy by its
//! digest. A package that changes or goes away afterwards changes nothing.
//!
//! Reading the current theme never fails: a theme that is missing, damaged
//! or no longer passes the format's checks is logged, and the classic theme
//! stands in for it.

use std::sync::{Arc, Mutex, PoisonError};

use bookclerk_library::StoredTheme;
use bookclerk_plugin_abi::notifications::check_message_theme;
use bookclerk_plugin_abi::{MessageTheme, MessageThemeLogo};
use bookclerk_theme::{EmailRole, LogoSlot, Theme, ThemeRevision};
use serde::{Deserialize, Serialize};

use super::documents::{
    self, import_if_absent, load_document, replace_document, DocumentKey, ReplaceOutcome,
    StoredDocument,
};
use super::ConfigActor;
use crate::error::{LibraryError, Result};
use crate::store::LibraryStore;

pub use bookclerk_library::config_documents::documents::THEME_NAMESPACE;

/// Schema version of the document.
const SCHEMA_VERSION: i64 = 1;

/// The document's body.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ThemeDocument {
    /// The chosen theme; `None` for the classic look.
    #[serde(default)]
    theme: Option<ThemeSelection>,
}

/// The theme an administrator chose, and where it came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThemeSelection {
    /// Digest of the frozen theme.
    pub revision: String,
    /// Plugin key of the package it was read from.
    pub plugin_key: String,
    /// Version of that package.
    pub version: String,
}

/// The theme the library chose, or `None` while it uses the classic one.
///
/// # Errors
///
/// Returns the read error, or an error when the stored document is invalid
/// or of an unknown schema.
pub async fn selected_theme(store: &LibraryStore) -> Result<Option<ThemeSelection>> {
    let stored = load_document(store, &DocumentKey::library(THEME_NAMESPACE)).await?;
    Ok(match stored {
        Some(stored) => parse(&stored)?.theme,
        None => None,
    })
}

/// The theme to show now: the chosen one, or the classic one when none is
/// chosen or the chosen one can't be used.
pub async fn current_theme(store: &LibraryStore) -> Arc<Theme> {
    match chosen(store).await {
        Ok(theme) => theme,
        Err(err) => {
            tracing::warn!(error = %err, "the library's theme can't be used; showing the classic look");
            Arc::new(Theme::classic())
        }
    }
}

/// The chosen theme, or the classic one when none is chosen.
async fn chosen(store: &LibraryStore) -> Result<Arc<Theme>> {
    let Some(selection) = selected_theme(store).await? else {
        return Ok(Arc::new(Theme::classic()));
    };
    let revision = ThemeRevision::parse(&selection.revision)
        .ok_or_else(|| LibraryError::Invalid("the chosen theme has no valid revision".into()))?;
    frozen_theme(store, &revision)
        .await?
        .ok_or_else(|| LibraryError::Invalid(format!("theme {} is not stored", selection.revision)))
}

/// The theme read last. A frozen theme never changes and is checked against
/// its digest when read, so a copy serves every library this process opens.
static LAST_READ: Mutex<Option<Arc<Theme>>> = Mutex::new(None);

/// A frozen theme by its digest, checked again. A theme stays readable for
/// at least `THEME_RETENTION_DAYS` after the library last used it.
///
/// # Arguments
///
/// * `store` - The library database.
/// * `revision` - The digest a message or page named.
///
/// # Returns
///
/// `None` when no theme with that digest is stored.
///
/// # Errors
///
/// Returns the read error, or [`LibraryError::Invalid`] when the stored
/// theme does not pass the format's checks.
pub async fn frozen_theme(
    store: &LibraryStore,
    revision: &ThemeRevision,
) -> Result<Option<Arc<Theme>>> {
    let last = LAST_READ
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    if let Some(last) = last.filter(|theme| theme.revision() == *revision) {
        return Ok(Some(last));
    }
    let Some(stored) = store.stored_theme(revision.as_str()).await? else {
        return Ok(None);
    };
    let theme = Theme::from_json(stored.document_json.as_bytes(), revision, |slot| {
        let logo = stored
            .logos
            .iter()
            .find(|(name, _)| name == slot_name(slot));
        logo.map(|(_, png)| png.clone())
    })
    .map_err(|err| LibraryError::Invalid(format!("theme {}: {err}", revision.as_str())))?;
    let theme = Arc::new(theme);
    *LAST_READ.lock().unwrap_or_else(PoisonError::into_inner) = Some(Arc::clone(&theme));
    Ok(Some(theme))
}

/// Name a logo's row is stored under.
fn slot_name(slot: LogoSlot) -> &'static str {
    match slot {
        LogoSlot::Light => "light",
        LogoSlot::Dark => "dark",
    }
}

/// Freezes `theme` and makes it the library's look. Choosing the theme in use
/// again repairs its stored copy.
///
/// # Arguments
///
/// * `store` - The library database.
/// * `actor` - Who is choosing, for authorization and the audit log.
/// * `theme` - The checked theme of the package.
/// * `plugin_key` - The package's plugin key.
/// * `version` - The package's version.
///
/// # Returns
///
/// Whether the look changed, a repair included.
///
/// # Errors
///
/// Returns an error when the actor may not write, or
/// [`LibraryError::Conflict`] when the document keeps changing underneath.
pub async fn select_theme(
    store: &LibraryStore,
    actor: &ConfigActor,
    theme: &Theme,
    plugin_key: &str,
    version: &str,
) -> Result<bool> {
    let revision = theme.revision().as_str().to_string();
    let readable = matches!(frozen_theme(store, &theme.revision()).await, Ok(Some(_)));
    let logos = theme.logos().map_or_else(Vec::new, |logos| {
        [LogoSlot::Light, LogoSlot::Dark]
            .into_iter()
            .map(|slot| {
                (
                    slot_name(slot).to_string(),
                    logos.get(slot).bytes().to_vec(),
                )
            })
            .collect()
    });
    store
        .store_theme(&StoredTheme {
            revision: revision.clone(),
            plugin_key: plugin_key.to_string(),
            plugin_version: version.to_string(),
            document_json: theme.to_json(),
            logos,
        })
        .await?;
    choose(
        store,
        actor,
        Some(ThemeSelection {
            revision,
            plugin_key: plugin_key.to_string(),
            version: version.to_string(),
        }),
        !readable,
    )
    .await
}

/// Goes back to the classic look.
///
/// # Returns
///
/// Whether the look changed.
///
/// # Errors
///
/// As [`select_theme`].
pub async fn reset_theme(store: &LibraryStore, actor: &ConfigActor) -> Result<bool> {
    choose(store, actor, None, false).await
}

/// Goes back to the classic look when the library uses a theme of
/// `plugin_key`, because that package is being uninstalled.
///
/// # Errors
///
/// As [`select_theme`].
pub(crate) async fn reset_theme_of(
    store: &LibraryStore,
    actor: &ConfigActor,
    plugin_key: &str,
) -> Result<()> {
    let chosen = selected_theme(store).await?;
    if chosen.is_some_and(|theme| theme.plugin_key == plugin_key) {
        reset_theme(store, actor).await?;
    }
    Ok(())
}

/// Writes the choice, then starts the retention of the theme it replaced.
/// With `repaired` it is written even when it is the choice already, so open
/// pages hear that the theme can be shown.
async fn choose(
    store: &LibraryStore,
    actor: &ConfigActor,
    theme: Option<ThemeSelection>,
    repaired: bool,
) -> Result<bool> {
    let key = DocumentKey::library(THEME_NAMESPACE);
    let wanted = ThemeDocument { theme };
    for attempt in 0..4 {
        let current = match load_document(store, &key).await? {
            Some(stored) => stored,
            None => {
                import_if_absent(
                    store,
                    actor,
                    &key,
                    SCHEMA_VERSION,
                    &to_json(&ThemeDocument::default())?,
                    "core-theme-default",
                )
                .await?
            }
        };
        let replaced = parse(&current)?;
        if replaced == wanted && !repaired {
            return Ok(false);
        }
        let operation_id = format!(
            "core-theme-{}-{attempt}-{}",
            current.revision,
            uuid::Uuid::new_v4().simple()
        );
        let written = replace_document(
            store,
            actor,
            &key,
            SCHEMA_VERSION,
            current.revision,
            &to_json(&wanted)?,
            &operation_id,
        )
        .await?;
        match written {
            ReplaceOutcome::Applied(_) => {
                let of = |document: &ThemeDocument| {
                    document.theme.as_ref().map(|theme| theme.revision.clone())
                };
                // The look has changed; old copies are only space.
                if let Err(err) = store
                    .retire_themes(of(&replaced).as_deref(), of(&wanted).as_deref())
                    .await
                {
                    tracing::warn!(error = %err, "old themes were not cleaned up");
                }
                return Ok(true);
            }
            ReplaceOutcome::Conflict { .. } | ReplaceOutcome::Replayed { .. } => {}
        }
    }
    Err(LibraryError::Conflict(
        "core.theme kept changing; retry".into(),
    ))
}

/// What a notifier is given to lay messages out with: the theme's email
/// colours and fonts and its logo for light surfaces.
///
/// # Arguments
///
/// * `theme` - The library's theme ([`current_theme`]) or one a message was
///   designed with ([`frozen_theme`]).
#[must_use]
pub fn message_theme(theme: &Theme) -> MessageTheme {
    let email = theme.email();
    let color = |role| email.palette.get(role).to_string();
    // The format bounds every one of these far below the target type.
    let small = |pixels: u32| u16::try_from(pixels).unwrap_or(u16::MAX);
    MessageTheme {
        revision: theme.revision().as_str().to_string(),
        name: theme.name().to_string(),
        page: color(EmailRole::Page),
        card: color(EmailRole::Card),
        panel: color(EmailRole::Panel),
        text: color(EmailRole::Text),
        muted_text: color(EmailRole::MutedText),
        accent: color(EmailRole::Accent),
        line: color(EmailRole::Line),
        button_background: color(EmailRole::ButtonBackground),
        button_text: color(EmailRole::ButtonText),
        heading_font: email.heading_font.css(),
        body_font: email.body_font.css(),
        corner_radius_px: theme.corners().email_px().into(),
        logo: theme
            .logos()
            .map_or_else(MessageThemeLogo::default, |logos| {
                let logo = logos.get(LogoSlot::Light);
                MessageThemeLogo {
                    png: logo.bytes().to_vec(),
                    width: small(logo.width()),
                    height: small(logo.height()),
                    alt: logos.alt().to_string(),
                }
            }),
    }
}

/// What a message sent now is laid out with: [`message_theme`] of
/// [`current_theme`], or of the classic theme should the send checks refuse
/// it, so that a theme never keeps mail from going out.
pub async fn current_message_theme(store: &LibraryStore) -> MessageTheme {
    let theme = message_theme(&*current_theme(store).await);
    match check_message_theme(&theme) {
        Ok(()) => theme,
        Err(err) => {
            tracing::warn!(error = %err, "the library's theme can't be used in email; sending the classic look");
            message_theme(&Theme::classic())
        }
    }
}

/// Reads a stored document, failing closed on an unknown schema.
fn parse(stored: &StoredDocument) -> Result<ThemeDocument> {
    if stored.schema_version != SCHEMA_VERSION {
        return Err(documents::unsupported(
            THEME_NAMESPACE,
            stored.schema_version,
        ));
    }
    serde_json::from_str(&stored.document_json).map_err(|err| invalid(&err))
}

/// Serializes the choice for storage.
fn to_json(document: &ThemeDocument) -> Result<String> {
    serde_json::to_string(document).map_err(|err| invalid(&err))
}

/// Error for a document that does not parse.
fn invalid(err: &serde_json::Error) -> LibraryError {
    LibraryError::Invalid(format!("invalid theme choice: {err}"))
}

#[cfg(test)]
// Test code: a failed unwrap is the test failing.
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use bookclerk_plugin_abi::notifications::is_layout_char;
    use bookclerk_theme::ThemeSource;

    /// The operator, who may choose.
    fn operator() -> ConfigActor {
        ConfigActor::Operator {
            id: "operator".into(),
        }
    }

    /// A checked theme named `name`, with a logo when `png` is given.
    fn theme(name: &str, png: Option<&[u8]>) -> Theme {
        let document = if png.is_some() {
            r#"{"schemaVersion":1,"logos":{"light":"logo.png","alt":"Reading room"}}"#
        } else {
            r#"{"schemaVersion":1,"corners":"square"}"#
        };
        ThemeSource::parse(document.as_bytes())
            .unwrap()
            .freeze(name, |_| png.map(<[u8]>::to_vec))
            .unwrap()
    }

    /// The library shows what was chosen, uninstalling the package goes back
    /// to the classic look, and a theme it used stays readable.
    #[tokio::test]
    async fn the_chosen_theme_is_shown_until_it_is_reset_or_uninstalled() {
        for profile in crate::test_support::Profile::ALL {
            let kit = crate::test_support::sqlite::memory(profile).await;
            let store = kit.store();
            let classic = Theme::classic();
            assert_eq!(*current_theme(store).await, classic);
            let member = ConfigActor::Member {
                id: "user:7".into(),
            };
            let square = theme("Square", None);
            assert!(
                select_theme(store, &member, &square, "path:/t#square", "1.0.0")
                    .await
                    .is_err()
            );
            assert_eq!(*current_theme(store).await, classic);

            assert!(
                select_theme(store, &operator(), &square, "path:/t#square", "1.0.0")
                    .await
                    .unwrap()
            );
            assert!(
                !select_theme(store, &operator(), &square, "path:/t#square", "1.0.0")
                    .await
                    .unwrap()
            );
            assert_eq!(*current_theme(store).await, square);
            assert_eq!(
                selected_theme(store).await.unwrap().unwrap().plugin_key,
                "path:/t#square"
            );
            crate::clear_install(store, &operator(), "path:/t#other")
                .await
                .unwrap();
            assert_eq!(*current_theme(store).await, square);
            crate::clear_install(store, &operator(), "path:/t#square")
                .await
                .unwrap();
            assert_eq!(*current_theme(store).await, classic);
            let kept = frozen_theme(store, &square.revision()).await.unwrap();
            assert_eq!(kept.as_deref(), Some(&square));
        }
    }

    /// A choice whose frozen copy is gone or damaged shows the classic look.
    #[tokio::test]
    async fn a_theme_that_cannot_be_read_falls_back_to_classic() {
        let kit = crate::test_support::sqlite::memory(crate::test_support::Profile::ALL[0]).await;
        let store = kit.store();
        let mut stored = StoredTheme {
            revision: "ab".repeat(32),
            plugin_key: "path:/t#broken".into(),
            plugin_version: "1.0.0".into(),
            document_json: "{}".into(),
            logos: Vec::new(),
        };
        let choice = |revision: &str| {
            Some(ThemeSelection {
                revision: revision.into(),
                plugin_key: "path:/t#broken".into(),
                version: "1.0.0".into(),
            })
        };
        for (revision, document) in [
            ("cd".repeat(32), None),
            ("not a digest".into(), None),
            (stored.revision.clone(), Some("{}".to_string())),
        ] {
            if let Some(document) = document {
                stored.document_json = document;
                store.store_theme(&stored).await.unwrap();
            }
            choose(store, &operator(), choice(&revision), false)
                .await
                .unwrap();
            assert_eq!(*current_theme(store).await, Theme::classic());
        }
    }

    /// Choosing a theme again repairs a damaged copy and says so.
    #[tokio::test]
    async fn choosing_a_damaged_theme_again_repairs_it() {
        for profile in crate::test_support::Profile::ALL {
            let kit = crate::test_support::sqlite::memory(profile).await;
            let store = kit.store();
            let name = format!("Damaged {profile:?}");
            let png = include_bytes!("../../../packages/email/assets/mark-64.png");
            let good = theme(&name[..name.len().min(60)], Some(png));
            let key = "path:/t#damaged";
            store
                .store_theme(&StoredTheme {
                    revision: good.revision().as_str().into(),
                    plugin_key: key.into(),
                    plugin_version: "1.0.0".into(),
                    document_json: "{}".into(),
                    logos: Vec::new(),
                })
                .await
                .unwrap();
            let selection = ThemeSelection {
                revision: good.revision().as_str().into(),
                plugin_key: key.into(),
                version: "1.0.0".into(),
            };
            choose(store, &operator(), Some(selection), false)
                .await
                .unwrap();
            assert_eq!(*current_theme(store).await, Theme::classic());
            for repaired in [true, false] {
                let changed = select_theme(store, &operator(), &good, key, "1.0.0").await;
                assert_eq!(changed.unwrap(), repaired);
                assert_eq!(*current_theme(store).await, good);
            }
        }
    }

    /// Every theme the format accepts makes a look the send checks accept.
    #[test]
    fn a_message_look_passes_the_send_checks() {
        let classic = message_theme(&Theme::classic());
        check_message_theme(&classic).unwrap();
        assert_eq!(classic.logo, MessageThemeLogo::default());
        assert_eq!(classic.corner_radius_px, 6);
        let png = include_bytes!("../../../packages/email/assets/mark-64.png");
        let with_logo = message_theme(&theme("Room", Some(png)));
        check_message_theme(&with_logo).unwrap();
        assert_eq!((with_logo.logo.width, with_logo.logo.height), (64, 64));
        assert_eq!(with_logo.logo.alt, "Reading room");

        // The longest name, in the widest characters.
        check_message_theme(&message_theme(&theme(&"\u{1F4DA}".repeat(64), None))).unwrap();
        let freeze = |name: &str| {
            let source = ThemeSource::parse(br#"{"schemaVersion":1}"#).unwrap();
            source.freeze(name, |_| None).is_ok()
        };
        for c in ('\0'..=char::MAX).filter(|c| c.is_control() || is_layout_char(*c)) {
            assert!(!freeze(&format!("a{c}b")), "{c:?}");
        }
    }
}
